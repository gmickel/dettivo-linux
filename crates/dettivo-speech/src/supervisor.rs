//! The engine supervisor (FR-D7): spawn on first need, keep warm, unload
//! and terminate after the idle timeout, restart with backoff after a
//! crash, degrade after three crashes in a row, clear on a successful
//! load. One instance per engine binary, requests serialised per engine.
//! The `SttEngine` implementations over it live in `engines`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use dettivo_engine_proto::{
    Backend, BackendPreference, DeviceInfo, DeviceKind, LoadParams, LoadedResult,
};
use serde_json::Value;

use crate::EngineError;
pub use crate::engines::{
    DIARIZE_BINARY, LLM_BINARY, PARAKEET_BINARY, ParakeetEngine, WHISPER_BINARY, WhisperEngine,
};
use crate::process::{EngineProcess, find_binary};
pub use crate::supervisor_types::{EngineStatus, EngineTransition, LlmLoad, Settings, StateHook};

#[path = "supervisor_status.rs"]
mod status;

#[path = "supervisor_recovery.rs"]
mod recovery;

#[path = "supervisor_probe.rs"]
mod probe;

#[path = "supervisor_warm.rs"]
mod warm;
pub use recovery::GPU_RETRY_CAP;
use recovery::{Fallback, Route, record_crash};
pub use warm::{RequestGuard, WARM_UP_SKIP};

struct Slot {
    process: Option<EngineProcess>,
    loaded: Option<LoadedResult>,
    /// The complete `load` the engine holds; any difference reloads.
    params: Option<LoadParams>,
    /// The caller's requested backend preference before cache/fallback routing.
    requested_preference: Option<BackendPreference>,
    /// Monotonic counter bumped on every load, unload, discard, crash, or
    /// preference change so an off-slot probe promotion never overwrites a
    /// newer configuration.
    generation: u64,
    /// Cached `devices` inventory of the current child process (cleared on
    /// respawn/unload/discard).
    devices_inventory: Option<Vec<DeviceInfo>>,
    /// Original GPU identity `(device_kind, device_name, reason)` from the
    /// current load, preserved across transient in-process CPU fallback so a
    /// subsequent GPU inference restores accurate metadata (R3-9).
    gpu_identity: Option<(DeviceKind, Option<String>, String)>,
    /// An automatic load held on the CPU after the GPU failed it
    /// (Whisper's GPU load failed, an engine crashed on the GPU or ran out
    /// of its memory), until the hold passes, an unload or a new selection.
    fallback: Fallback,
    crashes: u32,
    next_allowed: Instant,
    /// The loaded model has run an inference (the warm-up or a take), so
    /// its GPU kernels are compiled; a new load clears it.
    warm: bool,
    /// When the running process last finished a real recognition; a new
    /// process clears it, so the warm-up skip never counts a take served
    /// by a process that is gone (ADR 0084).
    last_recognized: Option<Instant>,
}

/// The supervisor.
pub struct Supervisor {
    settings: Mutex<Settings>,
    slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>,
    snapshots: Mutex<HashMap<String, EngineStatus>>,
    hook: Mutex<Option<StateHook>>,
    /// Real requests per engine that have asked and not finished; a
    /// warm-up yields to them.
    pending: Mutex<HashMap<String, usize>>,
    /// Coordinated background integrated-GPU probe state (queued jobs,
    /// running workers, shutdown abort flags, and terminal-failure CPU pins).
    probes: Mutex<probe::ProbeState>,
}

impl Supervisor {
    /// A supervisor with `settings`.
    pub fn new(settings: Settings) -> Arc<Self> {
        Arc::new(Self {
            settings: Mutex::new(settings),
            slots: Mutex::new(HashMap::new()),
            snapshots: Mutex::new(HashMap::new()),
            hook: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            probes: Mutex::new(probe::ProbeState::default()),
        })
    }

    /// Installs the transition hook (one; the daemon's event bus).
    pub fn set_hook(&self, hook: StateHook) {
        *self.hook.lock().unwrap_or_else(|p| p.into_inner()) = Some(hook);
    }

    fn fire(&self, t: EngineTransition) {
        let hook = self.hook.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(h) = hook {
            h(t);
        }
    }

    fn transition(&self, s: &mut Slot, t: EngineTransition) {
        self.remember(&t.binary, s);
        self.fire(t);
    }

    /// Applies new settings (config reload).
    pub fn update(&self, settings: Settings) {
        *self.settings.lock().unwrap_or_else(|p| p.into_inner()) = settings;
    }

    fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn slot(&self, binary: &str) -> Arc<Mutex<Slot>> {
        self.slots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(binary.to_string())
            .or_insert_with(|| {
                Arc::new(Mutex::new(Slot {
                    process: None,
                    loaded: None,
                    params: None,
                    requested_preference: None,
                    generation: 0,
                    devices_inventory: None,
                    gpu_identity: None,
                    fallback: Fallback::default(),
                    crashes: 0,
                    next_allowed: Instant::now(),
                    warm: false,
                    last_recognized: None,
                }))
            })
            .clone()
    }

    /// Ensures `binary` runs with `model` loaded, spawning or restarting as
    /// needed, then runs `f` against it. A crash inside `f` is recorded.
    pub fn with_engine<T>(
        &self,
        binary: &str,
        model: &str,
        vad_model: Option<&str>,
        f: impl FnOnce(&mut EngineProcess, &LoadedResult) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.with_engine_on(
            binary,
            model,
            vad_model,
            BackendPreference::Auto,
            LlmLoad::default(),
            f,
        )
    }

    /// `with_engine` with the backend preference the `load` carries
    /// (`[engines.<name>] backend`) and, for the language model engine,
    /// the context length and the LoRA adapter.
    pub fn with_engine_on<T>(
        &self,
        binary: &str,
        model: &str,
        vad_model: Option<&str>,
        backend_preference: BackendPreference,
        llm: LlmLoad,
        f: impl FnOnce(&mut EngineProcess, &LoadedResult) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.with_engine_load(
            binary,
            LoadParams {
                model: model.to_string(),
                backend_preference,
                vad_model: vad_model.map(str::to_string),
                context_length: llm.context_length,
                lora: llm.lora,
                threads: None,
            },
            f,
        )
    }

    /// The general form: ensures `binary` runs with `params.model` loaded
    /// (sending `params` as the `load`), spawning or restarting as needed,
    /// then runs `f` against it. A crash inside `f` is recorded.
    pub fn with_engine_load<T>(
        &self,
        binary: &str,
        params: LoadParams,
        f: impl FnOnce(&mut EngineProcess, &LoadedResult) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.with_engine_slot(binary, binary, params, f)
    }

    /// `with_engine_load` for a second process of `binary` kept under its
    /// own `name` (the voice activity pass, `vad`), so neither process
    /// evicts what the other has loaded. Status and transitions carry `name`.
    pub fn with_engine_slot<T>(
        &self,
        name: &str,
        binary: &str,
        params: LoadParams,
        f: impl FnOnce(&mut EngineProcess, &LoadedResult) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.with_slot_then(name, binary, params, f, |_, _, _| {})
    }

    /// `with_engine_slot`, then `then` on a success while the slot is
    /// still locked, so what `f` proved about the loaded engine is never
    /// recorded against a load that followed it.
    fn with_slot_then<T>(
        &self,
        name: &str,
        binary: &str,
        params: LoadParams,
        f: impl FnOnce(&mut EngineProcess, &LoadedResult) -> Result<T, EngineError>,
        then: impl FnOnce(&Self, &mut Slot, &T),
    ) -> Result<T, EngineError> {
        let settings = self.settings();
        let slot = self.slot(name);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        let mut params = params;
        // Only here, before a request, does an engine change backend.
        let requested_preference = params.backend_preference;
        let orig_params = params.clone();
        match s.fallback.route(&params) {
            Route::Cpu => params.backend_preference = BackendPreference::Cpu,
            Route::RetryGpu => self.retry_gpu(&mut s, name),
            Route::Asked => {}
        }
        let result = self.with_locked(
            (name, binary),
            params,
            &orig_params,
            requested_preference,
            &settings,
            &mut s,
            f,
        );
        if let Ok(value) = &result {
            then(self, &mut s, value);
        }
        self.remember(name, &mut s);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn with_locked<T>(
        &self,
        (binary, program): (&str, &str),
        mut params: LoadParams,
        orig_params: &LoadParams,
        requested_preference: BackendPreference,
        settings: &Settings,
        s: &mut Slot,
        f: impl FnOnce(&mut EngineProcess, &LoadedResult) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        if s.crashes >= 3 && s.process.is_none() && Instant::now() < s.next_allowed {
            return Err(EngineError::Degraded);
        }
        if let Some(p) = s.process.as_mut() {
            if !p.alive() {
                tracing::warn!(engine = binary, "engine process is gone; restarting");
                s.process = None;
                s.loaded = None;
                s.params = None;
                s.requested_preference = None;
                s.devices_inventory = None;
                s.gpu_identity = None;
                s.generation += 1;
            }
        }
        if s.process.is_none() {
            if Instant::now() < s.next_allowed {
                std::thread::sleep(s.next_allowed.saturating_duration_since(Instant::now()));
            }
            let path = find_binary(program, settings.directory.as_deref())?;
            tracing::info!(engine = binary, path = %path.display(), "spawning engine");
            s.process = Some(EngineProcess::spawn(&path, settings.force_cpu)?);
            s.loaded = None;
            s.params = None;
            s.requested_preference = None;
            s.devices_inventory = None;
            s.gpu_identity = None;
            s.last_recognized = None;
            s.generation += 1;
            self.transition(
                s,
                EngineTransition {
                    binary: binary.to_string(),
                    state: "spawned",
                    model: None,
                    backend: None,
                    reason: None,
                },
            );
        }
        // Decide integrated-GPU probe / cache routing via a lightweight
        // `devices` query BEFORE loading any model weights so uncached iGPU
        // hosts load directly on CPU with zero Vulkan work on the serving path.
        let auto_plan = self.plan_auto_igpu(
            binary,
            program,
            &mut params,
            orig_params,
            requested_preference,
            settings,
            s,
        );
        let needs_load = s.loaded.is_none() || s.params.as_ref() != Some(&params);
        if !needs_load
            && (s.requested_preference != Some(requested_preference) || auto_plan.requires_cpu())
        {
            self.refresh_reused_policy(binary, requested_preference, auto_plan, s);
        } else if needs_load {
            let process = s.process.as_mut().expect("spawned above");
            let result = process.call(
                "load",
                serde_json::to_value(&params).unwrap_or(Value::Null),
                &[],
                settings.load_timeout,
                |_| {},
            );
            match result {
                Err(e @ (EngineError::Crashed(_) | EngineError::Transport(_)))
                    if program == WHISPER_BINARY
                        && params.backend_preference == BackendPreference::Auto
                        && !settings.force_cpu =>
                {
                    // ggml may abort instead of returning a load error. The
                    // supervisor survives, so retry in a fresh CPU process.
                    self.discard_uncertain(s, binary, &e);
                    s.fallback
                        .fall_back(params.clone(), settings.gpu_retry_hold);
                    let mut cpu = params;
                    cpu.backend_preference = BackendPreference::Cpu;
                    tracing::warn!(engine = binary, error = %e, "automatic load failed; retrying on CPU");
                    return self.with_locked(
                        (binary, program),
                        cpu,
                        orig_params,
                        requested_preference,
                        settings,
                        s,
                        f,
                    );
                }
                Ok(v) => {
                    let mut loaded: LoadedResult = match serde_json::from_value(v) {
                        Ok(l) => l,
                        Err(e) => {
                            // Child already processed `load`; discard so a
                            // malformed reply never leaves stale model metadata.
                            let err = EngineError::Transport(format!("load response: {e}"));
                            self.discard_uncertain(s, binary, &err);
                            return Err(err);
                        }
                    };
                    if auto_plan.requires_cpu() && loaded.backend != Backend::Cpu {
                        let err = EngineError::Transport(format!(
                            "expected CPU park while probing integrated GPU, got {:?}",
                            loaded.backend
                        ));
                        self.discard_uncertain(s, binary, &err);
                        return Err(err);
                    }
                    s.crashes = 0;
                    s.warm = auto_plan.starts_warm() && loaded.backend == Backend::Cpu;
                    s.generation += 1;
                    if s.fallback.active() && loaded.backend == dettivo_engine_proto::Backend::Cpu {
                        loaded.reason = format!(
                            "CPU fallback after the automatic backend failed; {}",
                            loaded.reason
                        );
                    } else if let Some(reason) = auto_plan.matching_reason(&loaded) {
                        loaded.reason = reason.to_string();
                    }
                    if requested_preference != BackendPreference::Auto {
                        self.cancel_slot_probe(binary);
                    }
                    s.gpu_identity = (loaded.backend != Backend::Cpu).then(|| {
                        (
                            loaded.device_kind.unwrap_or(DeviceKind::Discrete),
                            loaded.device_name.clone(),
                            loaded.reason.clone(),
                        )
                    });
                    tracing::info!(engine = binary, backend = ?loaded.backend, "engine loaded");
                    let transition = EngineTransition {
                        binary: binary.to_string(),
                        state: "loaded",
                        model: Some(loaded.model.clone()),
                        backend: Some(loaded.backend),
                        reason: Some(loaded.reason.clone()),
                    };
                    let generation = s.generation;
                    s.loaded = Some(loaded);
                    s.params = Some(params);
                    s.requested_preference = Some(requested_preference);
                    self.transition(s, transition);
                    if let Some(job) = auto_plan.into_probe_job(generation) {
                        self.enqueue_probe(job);
                    }
                }
                Err(EngineError::Crashed(tail)) => {
                    let transition = record_crash(s, binary, &tail);
                    self.transition(s, transition);
                    return Err(EngineError::Crashed(tail));
                }
                Err(e) => {
                    // A load that did not answer may still finish later; a
                    // request for the previous model would then run against
                    // this one. The process goes, and the next request
                    // loads afresh.
                    self.discard_uncertain(s, binary, &e);
                    if let EngineError::Transport(why) = &e {
                        let transition = record_crash(s, binary, why);
                        self.transition(s, transition);
                    }
                    return Err(e);
                }
            }
        }
        let loaded = s.loaded.clone().expect("loaded above");
        let process = s.process.as_mut().expect("spawned above");
        // ggml aborts, or answers out of memory, when the GPU is full (a
        // game holding it); the retry and later requests then run on the CPU.
        let on_gpu = s
            .params
            .clone()
            .filter(|p| p.backend_preference == BackendPreference::Auto)
            .filter(|_| loaded.backend != Backend::Cpu && !settings.force_cpu);
        match f(process, &loaded) {
            Err(EngineError::Crashed(tail)) => {
                let transition = record_crash(s, binary, &tail);
                self.transition(s, transition);
                if let Some(params) = on_gpu {
                    tracing::warn!(
                        engine = binary,
                        "engine crashed on the GPU; running it on CPU"
                    );
                    s.fallback.fall_back(params, settings.gpu_retry_hold);
                }
                Err(EngineError::Crashed(tail))
            }
            Err(e @ EngineError::Engine { .. })
                if on_gpu.is_some() && e.to_string().contains("OutOfDeviceMemory") =>
            {
                self.discard_uncertain(s, binary, &e);
                if let Some(params) = on_gpu {
                    s.fallback.fall_back(params, settings.gpu_retry_hold);
                }
                Err(e)
            }
            Err(e @ EngineError::Transport(_)) => {
                self.discard_uncertain(s, binary, &e);
                Err(e)
            }
            Ok(v) => {
                if on_gpu.is_some() {
                    s.fallback.gpu_worked();
                }
                Ok(v)
            }
            other => other,
        }
    }

    /// Whether the engines are spawned with `DETTIVO_FORCE_CPU=1`.
    pub fn force_cpu(&self) -> bool {
        self.settings().force_cpu
    }
}
