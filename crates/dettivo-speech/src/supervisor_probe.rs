//! Automatic integrated-GPU vs CPU micro-probe over the supervisor.
//!
//! Discrete GPUs and CPU-only hosts never probe. When an `auto` load lands on
//! an integrated Vulkan GPU with no matching entry in [`probe_cache`], the
//! supervisor runs one unmeasured Vulkan warm-up pass, one timed Vulkan pass,
//! and one timed CPU pass (yielding between steps whenever a real request is
//! waiting), persists the winner under `$XDG_CACHE_HOME/dettivo/`, and leaves
//! the engine loaded on the winning backend.

use std::time::{Duration, Instant};

use dettivo_engine_proto::{
    Backend, BackendPreference, DeviceKind, GenerateParams, LoadParams, LoadedResult,
    PromptProfile, RecognizeParams,
};
use serde_json::Value;

use crate::EngineError;
use crate::engines::LLM_BINARY;
use crate::probe_cache::{self, ProbeCache, ProbeEntry, ProbeKey};
use crate::probe_clip::{LLM_PROBE_MAX_TOKENS, LLM_PROBE_PROMPT, speech_pcm16k};
use crate::process::{EngineProcess, find_binary};
use crate::supervisor::{EngineTransition, Settings, Slot, Supervisor};

/// Maximum wait for a single probe pass.
const PROBE_PASS_TIMEOUT: Duration = Duration::from_secs(45);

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
    /// Rewrites `params.backend_preference` to `Cpu` when the cache chose CPU,
    /// and returns the human-readable probe reason when a cached verdict applies.
    pub(super) fn apply_cached_probe(
        &self,
        binary: &str,
        settings: &Settings,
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
        let cache = ProbeCache::load(cache_path);
        let entry = cache.get(&key)?;
        if entry.winner == Backend::Cpu {
            params.backend_preference = BackendPreference::Cpu;
        }
        Some(probe_cache::format_reason(entry))
    }

    /// True when `binary` is currently loaded on an integrated GPU under `auto`
    /// without a cached probe verdict and is not already being probed.
    pub fn needs_integrated_probe(&self, binary: &str) -> bool {
        let settings = self.settings();
        if settings.force_cpu || !probe_cache::is_probed_engine(binary) {
            return false;
        }
        let Some(cache_path) = settings.probe_cache_path.as_deref() else {
            return false;
        };
        if self
            .probing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(binary)
        {
            return false;
        }
        let slot = self.slot(binary);
        let Ok(mut s) = slot.try_lock() else {
            return false;
        };
        let Some((_, _, key)) = integrated_probe_target(binary, &mut s) else {
            return false;
        };
        ProbeCache::load(cache_path).get(&key).is_none()
    }

    /// Runs the one-time Vulkan-vs-CPU micro-probe if `binary` is loaded on an
    /// integrated GPU under `auto` with no cached verdict. Yields between steps
    /// if a real request arrives and never fails the caller.
    pub fn probe_if_integrated(&self, binary: &str) {
        let settings = self.settings();
        if settings.force_cpu || !probe_cache::is_probed_engine(binary) {
            return;
        }
        let Some(cache_path) = settings.probe_cache_path.clone() else {
            return;
        };
        {
            let mut probing = self.probing.lock().unwrap_or_else(|p| p.into_inner());
            if !probing.insert(binary.to_string()) {
                return;
            }
        }
        let _guard = ProbeGuard {
            supervisor: self,
            binary: binary.to_string(),
        };

        let slot = self.slot(binary);
        let (orig_params, device_name, key) = {
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            let Some(target) = integrated_probe_target(binary, &mut s) else {
                return;
            };
            let cache = ProbeCache::load(&cache_path);
            if let Some(entry) = cache.get(&target.2) {
                if let Some(loaded) = s.loaded.as_mut() {
                    loaded.reason = probe_cache::format_reason(entry);
                }
                self.remember(binary, &mut s);
                return;
            }
            target
        };

        tracing::info!(
            engine = binary,
            device = %device_name,
            "probing integrated GPU vs CPU"
        );

        // Pass 1: unmeasured Vulkan warm-up at the exact probe shape.
        if self.waiting(binary) {
            return;
        }
        let warm_ok = {
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            if !slot_matches_vulkan(&mut s, &orig_params) {
                return;
            }
            let process = s.process.as_mut().expect("checked alive");
            run_probe_pass(binary, process).is_ok()
        };
        if !warm_ok {
            tracing::warn!(engine = binary, "integrated GPU probe warm-up failed");
            return;
        }

        // Pass 2: measured steady-state Vulkan pass.
        if self.waiting(binary) {
            return;
        }
        let vulkan_ms = {
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            if !slot_matches_vulkan(&mut s, &orig_params) {
                return;
            }
            let process = s.process.as_mut().expect("checked alive");
            let started = Instant::now();
            match run_probe_pass(binary, process) {
                Ok(()) => started.elapsed().as_secs_f64() * 1000.0,
                Err(e) => {
                    tracing::warn!(engine = binary, error = %e, "integrated GPU probe Vulkan pass failed");
                    return;
                }
            }
        };

        // Pass 3: reload on CPU, time one pass, persist verdict, leave winning backend loaded.
        if self.waiting(binary) {
            return;
        }
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        if !slot_matches_vulkan(&mut s, &orig_params) {
            return;
        }
        let cpu_params = LoadParams {
            backend_preference: BackendPreference::Cpu,
            ..orig_params.clone()
        };
        let cpu_loaded = match load_in_place(
            s.process.as_mut().expect("checked alive"),
            &cpu_params,
            settings.load_timeout,
        ) {
            Ok(loaded) => loaded,
            Err(e) => {
                tracing::warn!(engine = binary, error = %e, "integrated GPU probe CPU load failed");
                self.discard_uncertain(&mut s, binary, &e);
                return;
            }
        };
        s.loaded = Some(cpu_loaded);
        s.params = Some(cpu_params);
        s.warm = true;

        let cpu_ms = {
            let process = s.process.as_mut().expect("alive after load");
            let started = Instant::now();
            match run_probe_pass(binary, process) {
                Ok(()) => started.elapsed().as_secs_f64() * 1000.0,
                Err(e) => {
                    tracing::warn!(engine = binary, error = %e, "integrated GPU probe CPU pass failed");
                    self.remember(binary, &mut s);
                    return;
                }
            }
        };

        let winner = probe_cache::choose_winner(cpu_ms, vulkan_ms);
        let entry = ProbeEntry {
            key,
            winner,
            device_name,
            cpu_ms,
            vulkan_ms,
            probed_unix: probe_cache::now_unix(),
        };
        let mut cache = ProbeCache::load(&cache_path);
        cache.upsert(entry.clone());
        if let Err(e) = cache.save(&cache_path) {
            tracing::warn!(path = %cache_path.display(), error = %e, "failed to save backend probe cache");
        }
        let reason = probe_cache::format_reason(&entry);
        tracing::info!(
            engine = binary,
            winner = ?winner,
            cpu_ms = cpu_ms.round() as u64,
            vulkan_ms = vulkan_ms.round() as u64,
            "integrated GPU probe complete"
        );

        match winner {
            Backend::Cpu => {
                if let Some(loaded) = s.loaded.as_mut() {
                    loaded.reason = reason.clone();
                }
                let model = s.loaded.as_ref().map(|l| l.model.clone());
                self.transition(
                    &mut s,
                    EngineTransition {
                        binary: binary.to_string(),
                        state: "loaded",
                        model: model.clone(),
                        backend: Some(Backend::Cpu),
                        reason: Some(reason),
                    },
                );
                self.transition(
                    &mut s,
                    EngineTransition {
                        binary: binary.to_string(),
                        state: "warm",
                        model,
                        backend: Some(Backend::Cpu),
                        reason: None,
                    },
                );
            }
            Backend::Vulkan | Backend::Cuda => {
                match load_in_place(
                    s.process.as_mut().expect("alive"),
                    &orig_params,
                    settings.load_timeout,
                ) {
                    Ok(mut vk_loaded) => {
                        vk_loaded.reason = reason.clone();
                        let model = Some(vk_loaded.model.clone());
                        let backend = vk_loaded.backend;
                        s.loaded = Some(vk_loaded);
                        s.params = Some(orig_params);
                        s.warm = false;
                        self.transition(
                            &mut s,
                            EngineTransition {
                                binary: binary.to_string(),
                                state: "loaded",
                                model,
                                backend: Some(backend),
                                reason: Some(reason),
                            },
                        );
                    }
                    Err(e) => {
                        tracing::warn!(engine = binary, error = %e, "integrated GPU probe reload on Vulkan failed; staying on CPU");
                        self.remember(binary, &mut s);
                    }
                }
            }
        }
    }
}

fn integrated_probe_target(binary: &str, s: &mut Slot) -> Option<(LoadParams, String, ProbeKey)> {
    let alive = s.process.as_mut().is_some_and(EngineProcess::alive);
    if !alive {
        return None;
    }
    let loaded = s.loaded.as_ref()?;
    if loaded.backend != Backend::Vulkan || loaded.device_kind != Some(DeviceKind::Integrated) {
        return None;
    }
    let params = s.params.as_ref()?;
    if params.backend_preference != BackendPreference::Auto {
        return None;
    }
    let bin_path = s.process.as_ref().map(|p| p.binary.as_path());
    let key = probe_cache::current_key(binary, bin_path, &params.model);
    let device_name = loaded
        .device_name
        .clone()
        .unwrap_or_else(|| "integrated GPU".into());
    Some((params.clone(), device_name, key))
}

fn slot_matches_vulkan(s: &mut Slot, orig_params: &LoadParams) -> bool {
    s.process.as_mut().is_some_and(EngineProcess::alive)
        && s.params.as_ref() == Some(orig_params)
        && s.loaded
            .as_ref()
            .is_some_and(|l| l.backend == Backend::Vulkan)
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

fn run_probe_pass(binary: &str, process: &mut EngineProcess) -> Result<(), EngineError> {
    if binary == LLM_BINARY {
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
        )?;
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
        )?;
    }
    Ok(())
}
