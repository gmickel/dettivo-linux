//! Automatic integrated-GPU vs CPU micro-probe over the supervisor.
//!
//! Discrete GPUs and CPU-only hosts never probe. When an uncached `auto` load
//! lands on an integrated Vulkan GPU, the supervisor parks the serving slot on
//! CPU immediately so early dictation or generation is never blocked behind
//! shader compilation, then runs the Vulkan-vs-CPU comparison in a dedicated
//! ephemeral engine process off the serving slot lock. Every pass checks the
//! actual backend returned in the response, LLM probes always use a 1024-token
//! context, cache updates are serialized across engines, and any probe or cache
//! write failure leaves the serving slot safely on CPU.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dettivo_engine_proto::{
    Backend, BackendPreference, DeviceKind, GenerateParams, LoadParams, LoadedResult,
    PromptProfile, RecognizeParams,
};
use serde_json::{Value, json};

use crate::EngineError;
use crate::engines::LLM_BINARY;
use crate::probe_cache::{self, ProbeCache, ProbeEntry, ProbeKey};
use crate::probe_clip::{LLM_PROBE_MAX_TOKENS, LLM_PROBE_PROMPT, speech_pcm16k};
use crate::process::{EngineProcess, find_binary};
use crate::supervisor::{EngineTransition, Settings, Slot, Supervisor};

/// Maximum wait for a single probe pass.
const PROBE_PASS_TIMEOUT: Duration = Duration::from_secs(45);
/// Fixed context length used for both passes of the LLM probe (ADR 0115).
const LLM_PROBE_CONTEXT_LENGTH: u32 = 1024;

/// A queued integrated-GPU probe waiting to run off the serving slot.
#[derive(Debug, Clone)]
pub(super) struct ProbeJob {
    pub binary: String,
    pub binary_path: PathBuf,
    pub orig_params: LoadParams,
    pub device_name: String,
    pub key: ProbeKey,
    pub cache_path: PathBuf,
}

/// Terminates an ephemeral probe engine process on drop.
struct TempProcess(EngineProcess);

impl Drop for TempProcess {
    fn drop(&mut self) {
        let _ = self
            .0
            .call("unload", json!({}), &[], Duration::from_secs(2), |_| {});
        self.0.terminate();
    }
}

/// RAII guard clearing an in-flight probe marker for one engine binary.
struct ProbeGuard<'a> {
    supervisor: &'a Supervisor,
    binary: String,
}

impl Drop for ProbeGuard<'_> {
    fn drop(&mut self) {
        self.supervisor
            .probing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.binary);
    }
}

impl Supervisor {
    /// Checks the persistent integrated-GPU probe cache before an `auto` load.
    /// Rewrites `params.backend_preference` to `Cpu` when the cache chose CPU
    /// or while an uncached probe is already running on the serving CPU slot.
    pub(super) fn apply_cached_probe(
        &self,
        binary: &str,
        settings: &Settings,
        s: &Slot,
        params: &mut LoadParams,
    ) -> Option<String> {
        if settings.force_cpu
            || params.backend_preference != BackendPreference::Auto
            || !probe_cache::is_probed_engine(binary)
        {
            return None;
        }
        let cache_path = settings.probe_cache_path.as_deref()?;
        let bin_path = find_binary(binary, settings.directory.as_deref()).ok();
        let key = probe_cache::current_key(binary, bin_path.as_deref(), &params.model);
        if let Some(entry) = ProbeCache::load(cache_path).get(&key) {
            if entry.winner == Backend::Cpu {
                params.backend_preference = BackendPreference::Cpu;
            }
            return Some(probe_cache::format_reason(entry));
        }
        // Keep serving on CPU while an uncached integrated probe is queued or
        // running in the background so arriving requests never reload Vulkan.
        let probe_active = s.pending_probe.is_some()
            || self
                .probing
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains(binary);
        if probe_active
            && s.loaded
                .as_ref()
                .is_some_and(|l| l.backend == Backend::Cpu && l.model == params.model)
        {
            params.backend_preference = BackendPreference::Cpu;
            return s.loaded.as_ref().map(|l| l.reason.clone());
        }
        None
    }

    /// Called right after an uncached `auto` load lands on an integrated GPU:
    /// parks the serving slot on CPU immediately (so early requests are never
    /// blocked behind shader compilation or held-key rounds) and queues an
    /// off-slot [`ProbeJob`].
    pub(super) fn park_uncached_integrated(
        &self,
        binary: &str,
        orig_params: &LoadParams,
        loaded: &mut LoadedResult,
        effective_params: &mut LoadParams,
        settings: &Settings,
        s: &mut Slot,
    ) {
        if settings.force_cpu
            || orig_params.backend_preference != BackendPreference::Auto
            || !probe_cache::is_probed_engine(binary)
            || loaded.backend != Backend::Vulkan
            || loaded.device_kind != Some(DeviceKind::Integrated)
        {
            return;
        }
        let Some(cache_path) = settings.probe_cache_path.clone() else {
            return;
        };
        let Some(binary_path) = s.process.as_ref().map(|p| p.binary.clone()) else {
            return;
        };
        let key = probe_cache::current_key(binary, Some(&binary_path), &orig_params.model);
        if let Some(entry) = ProbeCache::load(&cache_path).get(&key) {
            if entry.winner == Backend::Vulkan {
                loaded.reason = probe_cache::format_reason(entry);
            }
            return;
        }
        let device_name = loaded
            .device_name
            .clone()
            .unwrap_or_else(|| "integrated GPU".into());
        let cpu_params = LoadParams {
            backend_preference: BackendPreference::Cpu,
            ..orig_params.clone()
        };
        let process = s.process.as_mut().expect("alive after load");
        match load_in_place(process, &cpu_params, settings.load_timeout) {
            Ok(mut cpu_loaded) => {
                cpu_loaded.reason = format!("CPU while probing integrated GPU ({device_name})");
                *loaded = cpu_loaded;
                *effective_params = cpu_params;
                s.warm = true;
                s.pending_probe = Some(ProbeJob {
                    binary: binary.to_string(),
                    binary_path,
                    orig_params: orig_params.clone(),
                    device_name,
                    key,
                    cache_path,
                });
            }
            Err(e) => {
                tracing::warn!(
                    engine = binary,
                    error = %e,
                    "failed to park uncached integrated GPU engine on CPU"
                );
            }
        }
    }

    /// Spawns a background thread to run any queued integrated-GPU probe for
    /// `binary`, if one is pending and none is already running.
    pub fn spawn_pending_probe(self: &Arc<Self>, binary: &str) {
        let slot = self.slot(binary);
        let job = {
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            let mut probing = self.probing.lock().unwrap_or_else(|p| p.into_inner());
            if probing.contains(binary) {
                return;
            }
            let Some(job) = s.pending_probe.take() else {
                return;
            };
            probing.insert(binary.to_string());
            job
        };
        let sup = Arc::clone(self);
        let name = format!("backend-probe-{}", job.binary);
        if std::thread::Builder::new()
            .name(name)
            .spawn(move || sup.run_probe_job(job))
            .is_err()
        {
            self.probing
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(binary);
        }
    }

    /// Runs `job` in an ephemeral engine process without holding the serving
    /// slot lock during inference passes, then updates the serving slot when
    /// the verdict is written.
    fn run_probe_job(&self, job: ProbeJob) {
        let _guard = ProbeGuard {
            supervisor: self,
            binary: job.binary.clone(),
        };
        let settings = self.settings();
        if settings.force_cpu {
            return;
        }
        tracing::info!(
            engine = %job.binary,
            device = %job.device_name,
            "probing integrated GPU vs CPU"
        );
        let measured = self.measure_ephemeral(&job, settings.load_timeout);
        let Some((cpu_ms, vulkan_ms)) = measured else {
            return;
        };
        let winner = probe_cache::choose_winner(cpu_ms, vulkan_ms);
        let entry = ProbeEntry {
            key: job.key.clone(),
            winner,
            device_name: job.device_name.clone(),
            cpu_ms,
            vulkan_ms,
            probed_unix: probe_cache::now_unix(),
        };
        if let Err(e) = ProbeCache::record(&job.cache_path, entry.clone()) {
            // R5: a cache I/O failure falls back to CPU safely instead of
            // switching to Vulkan without a persisted verdict.
            tracing::warn!(
                path = %job.cache_path.display(),
                error = %e,
                "failed to save backend probe cache; keeping CPU"
            );
            return;
        }
        let reason = probe_cache::format_reason(&entry);
        tracing::info!(
            engine = %job.binary,
            winner = ?winner,
            cpu_ms = cpu_ms.round() as u64,
            vulkan_ms = vulkan_ms.round() as u64,
            "integrated GPU probe complete"
        );
        self.apply_probe_verdict(&job, winner, reason, settings.load_timeout);
    }

    fn measure_ephemeral(&self, job: &ProbeJob, load_timeout: Duration) -> Option<(f64, f64)> {
        if self.waiting(&job.binary) {
            self.requeue_probe(job);
            return None;
        }
        let mut proc = match EngineProcess::spawn(&job.binary_path, false) {
            Ok(p) => TempProcess(p),
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe spawn failed");
                return None;
            }
        };
        let mut vk_params = job.orig_params.clone();
        if job.binary == LLM_BINARY {
            vk_params.context_length = Some(LLM_PROBE_CONTEXT_LENGTH);
        }
        let vk_loaded = match load_in_place(&mut proc.0, &vk_params, load_timeout) {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan load failed; keeping CPU");
                return None;
            }
        };
        if vk_loaded.backend != Backend::Vulkan
            || vk_loaded.device_kind != Some(DeviceKind::Integrated)
        {
            return None;
        }
        if self.waiting(&job.binary) {
            self.requeue_probe(job);
            return None;
        }
        // Pass 1: unmeasured Vulkan warm-up at the exact probe shape.
        if let Err(e) = run_probe_pass(&job.binary, &mut proc.0, Backend::Vulkan) {
            tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan warm-up failed; keeping CPU");
            return None;
        }
        if self.waiting(&job.binary) {
            self.requeue_probe(job);
            return None;
        }
        // Pass 2: timed steady-state Vulkan pass.
        let t_vk = Instant::now();
        if let Err(e) = run_probe_pass(&job.binary, &mut proc.0, Backend::Vulkan) {
            tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan pass failed; keeping CPU");
            return None;
        }
        let vulkan_ms = t_vk.elapsed().as_secs_f64() * 1000.0;

        if self.waiting(&job.binary) {
            self.requeue_probe(job);
            return None;
        }
        // Pass 3: reload ephemeral process on CPU and time one pass.
        let cpu_params = LoadParams {
            backend_preference: BackendPreference::Cpu,
            ..vk_params
        };
        let cpu_loaded = match load_in_place(&mut proc.0, &cpu_params, load_timeout) {
            Ok(l) if l.backend == Backend::Cpu => l,
            Ok(_) => {
                tracing::warn!(engine = %job.binary, "probe CPU load did not land on CPU");
                return None;
            }
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe CPU load failed");
                return None;
            }
        };
        let _ = cpu_loaded;
        let t_cpu = Instant::now();
        if let Err(e) = run_probe_pass(&job.binary, &mut proc.0, Backend::Cpu) {
            tracing::warn!(engine = %job.binary, error = %e, "probe CPU pass failed");
            return None;
        }
        let cpu_ms = t_cpu.elapsed().as_secs_f64() * 1000.0;
        Some((cpu_ms, vulkan_ms))
    }

    fn requeue_probe(&self, job: &ProbeJob) {
        let slot = self.slot(&job.binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        if s.pending_probe.is_none()
            && s.loaded
                .as_ref()
                .is_some_and(|l| l.model == job.orig_params.model)
        {
            s.pending_probe = Some(job.clone());
        }
    }

    fn apply_probe_verdict(
        &self,
        job: &ProbeJob,
        winner: Backend,
        reason: String,
        load_timeout: Duration,
    ) {
        let slot = self.slot(&job.binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        let same_model = s.process.as_mut().is_some_and(EngineProcess::alive)
            && s.requested_preference == Some(BackendPreference::Auto)
            && s.loaded
                .as_ref()
                .is_some_and(|l| l.model == job.orig_params.model);
        if !same_model {
            return;
        }
        match winner {
            Backend::Cpu => {
                if let Some(loaded) = s.loaded.as_mut() {
                    loaded.reason = reason.clone();
                }
                let model = s.loaded.as_ref().map(|l| l.model.clone());
                self.transition(
                    &mut s,
                    EngineTransition {
                        binary: job.binary.clone(),
                        state: "loaded",
                        model,
                        backend: Some(Backend::Cpu),
                        reason: Some(reason),
                    },
                );
            }
            Backend::Vulkan | Backend::Cuda => {
                let result = load_in_place(
                    s.process.as_mut().expect("checked alive"),
                    &job.orig_params,
                    load_timeout,
                );
                match result {
                    Ok(mut vk_loaded) => {
                        vk_loaded.reason = reason.clone();
                        let model = Some(vk_loaded.model.clone());
                        let backend = vk_loaded.backend;
                        s.loaded = Some(vk_loaded);
                        s.params = Some(job.orig_params.clone());
                        s.warm = false;
                        self.transition(
                            &mut s,
                            EngineTransition {
                                binary: job.binary.clone(),
                                state: "loaded",
                                model,
                                backend: Some(backend),
                                reason: Some(reason),
                            },
                        );
                    }
                    Err(e) => {
                        // The engine host drops its old model before attempting
                        // `load`, so a failed reload leaves the process empty:
                        // discard it rather than keeping stale CPU state.
                        tracing::warn!(
                            engine = %job.binary,
                            error = %e,
                            "Vulkan reload after probe failed; discarding engine so next request reloads cleanly"
                        );
                        self.discard_uncertain(&mut s, &job.binary, &e);
                    }
                }
            }
        }
    }
}

fn load_in_place(
    process: &mut EngineProcess,
    params: &LoadParams,
    timeout: Duration,
) -> Result<LoadedResult, EngineError> {
    let v = process.call(
        "load",
        serde_json::to_value(params).unwrap_or(Value::Null),
        &[],
        timeout,
        |_| {},
    )?;
    serde_json::from_value(v).map_err(|e| EngineError::Transport(format!("load response: {e}")))
}

fn run_probe_pass(
    binary: &str,
    process: &mut EngineProcess,
    expected: Backend,
) -> Result<(), EngineError> {
    let value = if binary == LLM_BINARY {
        let params = GenerateParams {
            prompt_profile: PromptProfile::Raw,
            system: None,
            user: LLM_PROBE_PROMPT.into(),
            max_tokens: LLM_PROBE_MAX_TOKENS,
            temperature: 0.0,
            stop: Vec::new(),
        };
        process.call(
            "generate",
            serde_json::to_value(&params).unwrap_or(Value::Null),
            &[],
            PROBE_PASS_TIMEOUT,
            |_| {},
        )?
    } else {
        let pcm = dettivo_engine_proto::pcm_to_bytes(&speech_pcm16k());
        let params = RecognizeParams {
            language: "en".into(),
            prompt: None,
            timestamps: false,
            vocabulary: None,
        };
        process.call(
            "recognize",
            serde_json::to_value(&params).unwrap_or(Value::Null),
            &[&pcm],
            PROBE_PASS_TIMEOUT,
            |_| {},
        )?
    };
    let actual: Backend = serde_json::from_value(value["backend"].clone())
        .map_err(|e| EngineError::Transport(format!("probe response missing backend ({e})")))?;
    if actual != expected {
        return Err(EngineError::Transport(format!(
            "probe expected backend {expected:?} but engine ran on {actual:?}"
        )));
    }
    Ok(())
}
