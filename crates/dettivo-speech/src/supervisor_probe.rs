//! Automatic integrated-GPU vs CPU micro-probe coordination over the
//! supervisor.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dettivo_engine_proto::{Backend, BackendPreference, DeviceKind, LoadParams, LoadedResult};
use serde_json::json;

use crate::engines::LLM_BINARY;
use crate::probe_cache::{self, ProbeCache, ProbeEntry};
use crate::process::EngineProcess;
use crate::supervisor::{EngineTransition, Settings, Slot, Supervisor};

#[path = "supervisor_probe_exec.rs"]
mod exec;
#[path = "supervisor_probe_types.rs"]
mod types;
use exec::{
    MeasureOutcome, StageOutcome, TempProcess, integrated_only_device, query_devices,
    same_non_backend,
};
use types::{ActiveWorker, ProbeJobTemplate};
pub(super) use types::{AutoPlan, ProbeJob, ProbeState};

impl Supervisor {
    /// Decides integrated-GPU routing via the lightweight `devices` query
    /// before loading model weights on `s`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_auto_igpu(
        &self,
        binary: &str,
        program: &str,
        params: &mut LoadParams,
        orig_params: &LoadParams,
        requested_preference: BackendPreference,
        settings: &Settings,
        s: &mut Slot,
    ) -> AutoPlan {
        if settings.force_cpu
            || requested_preference != BackendPreference::Auto
            || params.backend_preference != BackendPreference::Auto
            || !probe_cache::is_probed_engine(program)
            || s.fallback.active()
        {
            return AutoPlan::Default;
        }
        let Some(cache_path) = settings.probe_cache_path.clone() else {
            return AutoPlan::Default;
        };
        let Some(binary_path) = s.process.as_ref().map(|p| p.binary.clone()) else {
            return AutoPlan::Default;
        };
        let devices = match s.devices_inventory.as_ref() {
            Some(inv) => inv.clone(),
            None => match query_devices(s.process.as_mut().expect("spawned")) {
                Some(inv) => {
                    s.devices_inventory = Some(inv.clone());
                    inv
                }
                None => return AutoPlan::Default,
            },
        };
        let Some(device_name) = integrated_only_device(&devices) else {
            return AutoPlan::Default;
        };
        let load_profile = if program == LLM_BINARY {
            probe_cache::llm_load_profile(orig_params.context_length, orig_params.lora.as_deref())
        } else {
            String::new()
        };
        let key = probe_cache::current_key(
            program,
            Some(&binary_path),
            &orig_params.model,
            &load_profile,
            &device_name,
        );
        // Check active probe and in-memory terminal-failure pin FIRST (R3-6).
        {
            let probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            if probes.has_active_job(binary, &key, s.generation)
                && s.loaded
                    .as_ref()
                    .is_some_and(|l| l.backend == Backend::Cpu && l.model == orig_params.model)
                && s.params
                    .as_ref()
                    .is_some_and(|p| same_non_backend(p, orig_params))
            {
                params.backend_preference = BackendPreference::Cpu;
                return s
                    .loaded
                    .as_ref()
                    .map(|l| AutoPlan::PinnedCpu(l.reason.clone()))
                    .unwrap_or(AutoPlan::Default);
            }
            if probes.failed_cpu.contains(&key) {
                params.backend_preference = BackendPreference::Cpu;
                return AutoPlan::PinnedCpu(format!(
                    "CPU fallback after integrated GPU probe failed ({device_name})"
                ));
            }
        }
        if let Some(entry) = ProbeCache::load(&cache_path).get(&key) {
            if entry.winner == Backend::Cpu {
                params.backend_preference = BackendPreference::Cpu;
            }
            return AutoPlan::Cached {
                expected_backend: entry.winner,
                expected_device: (entry.winner == Backend::Vulkan)
                    .then(|| entry.device_name.clone()),
                reason: probe_cache::format_reason(entry),
            };
        }
        // Uncached integrated-GPU-only host: load CPU directly on the serving
        // slot (zero Vulkan shader compile on the serving path) and queue an
        // off-slot probe.
        params.backend_preference = BackendPreference::Cpu;
        AutoPlan::ParkCpu {
            reason: format!("CPU while probing integrated GPU ({device_name})"),
            job_template: Box::new(ProbeJobTemplate {
                binary: binary.to_string(),
                program: program.to_string(),
                binary_path,
                orig_params: orig_params.clone(),
                device_name,
                key,
                cache_path,
            }),
        }
    }

    /// Refreshes status, generation, and queued probes when an existing load
    /// is reused across a policy change (e.g. `auto -> cpu` to explicit `cpu`,
    /// or explicit `cpu` back to uncached `auto` on an iGPU-only host).
    pub(super) fn refresh_reused_policy(
        &self,
        binary: &str,
        requested_preference: BackendPreference,
        auto_plan: AutoPlan,
        s: &mut Slot,
    ) {
        s.requested_preference = Some(requested_preference);
        s.generation += 1;
        if requested_preference != BackendPreference::Auto {
            self.cancel_slot_probe(binary);
        }
        let generation = s.generation;
        let mut should_enqueue = false;
        if let Some(loaded) = s.loaded.as_mut() {
            if let Some(reason) = auto_plan.matching_reason(loaded) {
                loaded.reason = reason.to_string();
            } else if requested_preference == BackendPreference::Cpu
                && loaded.backend == Backend::Cpu
            {
                loaded.reason = "backend_preference = cpu".into();
            }
            should_enqueue = loaded.backend == Backend::Cpu;
            let transition = EngineTransition {
                binary: binary.to_string(),
                state: "loaded",
                model: Some(loaded.model.clone()),
                backend: Some(loaded.backend),
                reason: Some(loaded.reason.clone()),
            };
            self.transition(s, transition);
        }
        if should_enqueue && let Some(job) = auto_plan.into_probe_job(generation) {
            self.enqueue_probe(job);
        }
    }

    pub(super) fn enqueue_probe(&self, job: ProbeJob) {
        let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
        if probes.shutdown {
            return;
        }
        probes.queued.insert(job.binary.clone(), job);
    }

    pub(super) fn cancel_slot_probe(&self, binary: &str) {
        let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
        probes.queued.remove(binary);
        if let Some(active) = probes.running.get(binary) {
            active.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Signals every active probe worker to abort immediately and joins them
    /// so ephemeral probe children are killed and reaped before daemon exit.
    pub(super) fn shutdown_probes(&self) {
        let workers = {
            let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            probes.shutdown = true;
            probes.queued.clear();
            for active in probes.running.values() {
                active.cancel.store(true, Ordering::SeqCst);
            }
            std::mem::take(&mut probes.workers)
        };
        for handle in workers {
            let _ = handle.join();
        }
    }

    /// Spawns a background worker for any queued integrated-GPU probe on
    /// `binary`, if none is running and no real request is waiting.
    pub fn spawn_pending_probe(self: &Arc<Self>, binary: &str) {
        let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
        probes.prune_finished_workers();
        if probes.shutdown || probes.running.contains_key(binary) || self.waiting(binary) {
            return;
        }
        let Some(job) = probes.queued.remove(binary) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        probes.running.insert(
            binary.to_string(),
            ActiveWorker {
                key: job.key.clone(),
                generation: job.generation,
                cancel: Arc::clone(&cancel),
            },
        );
        let sup = Arc::clone(self);
        let name = format!("backend-probe-{}", job.binary);
        match std::thread::Builder::new()
            .name(name)
            .spawn(move || sup.probe_worker_loop(job, cancel))
        {
            Ok(handle) => probes.workers.push(handle),
            Err(_) => {
                probes.running.remove(binary);
            }
        }
    }

    fn probe_worker_loop(self: Arc<Self>, mut job: ProbeJob, mut cancel: Arc<AtomicBool>) {
        loop {
            let requeue = self.run_probe_once(&job, &cancel);
            let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            let binary = job.binary.clone();
            let cancelled = cancel.load(Ordering::SeqCst) || probes.shutdown;
            if requeue && !cancelled {
                probes.queued.entry(binary.clone()).or_insert(job);
            }
            if !probes.shutdown
                && !self.waiting(&binary)
                && let Some(next_job) = probes.queued.remove(&binary)
            {
                let next_cancel = Arc::new(AtomicBool::new(false));
                probes.running.insert(
                    binary,
                    ActiveWorker {
                        key: next_job.key.clone(),
                        generation: next_job.generation,
                        cancel: Arc::clone(&next_cancel),
                    },
                );
                job = next_job;
                cancel = next_cancel;
                continue;
            }
            probes.running.remove(&binary);
            return;
        }
    }

    fn run_probe_once(&self, job: &ProbeJob, cancel: &Arc<AtomicBool>) -> bool {
        let settings = self.settings();
        if settings.force_cpu || cancel.load(Ordering::SeqCst) {
            return false;
        }
        tracing::info!(
            engine = %job.binary,
            device = %job.device_name,
            "probing integrated GPU vs CPU"
        );
        let (cpu_ms, vulkan_ms, mut proc) =
            match self.measure_ephemeral(job, settings.load_timeout, cancel) {
                MeasureOutcome::Measured {
                    cpu_ms,
                    vulkan_ms,
                    proc,
                } => (cpu_ms, vulkan_ms, proc),
                MeasureOutcome::Yielded => return true,
                MeasureOutcome::Cancelled => return false,
                MeasureOutcome::Failed => {
                    self.record_terminal_failure(job, cancel);
                    return false;
                }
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
        let reason = probe_cache::format_reason(&entry);
        tracing::info!(
            engine = %job.binary,
            winner = ?winner,
            cpu_ms = cpu_ms.round() as u64,
            vulkan_ms = vulkan_ms.round() as u64,
            "integrated GPU probe complete"
        );
        match winner {
            Backend::Cpu => {
                drop(proc);
                match ProbeCache::record_checked(&job.cache_path, entry, cancel) {
                    Ok(true) => self.apply_cpu_verdict(job, reason, cancel),
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!(
                            path = %job.cache_path.display(),
                            error = %e,
                            "failed to save backend probe cache; keeping CPU"
                        );
                        self.record_terminal_failure(job, cancel);
                    }
                }
                false
            }
            Backend::Vulkan | Backend::Cuda => {
                match self.stage_vulkan_candidate(job, &mut proc, settings.load_timeout, cancel) {
                    StageOutcome::Staged(mut staged_loaded) => {
                        staged_loaded.reason = reason.clone();
                        self.promote_staged_vulkan(job, proc, staged_loaded, entry, reason, cancel)
                    }
                    StageOutcome::Yielded => true,
                    StageOutcome::Cancelled => false,
                    StageOutcome::Failed(why) => {
                        tracing::warn!(
                            engine = %job.binary,
                            why = %why,
                            "off-slot Vulkan staging failed; keeping serving CPU engine"
                        );
                        self.record_terminal_failure(job, cancel);
                        false
                    }
                }
            }
        }
    }

    fn record_terminal_failure(&self, job: &ProbeJob, cancel: &AtomicBool) {
        {
            let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            if probes.shutdown || cancel.load(Ordering::SeqCst) {
                return;
            }
            probes.failed_cpu.insert(job.key.clone());
        }
        let slot = self.slot(&job.binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        if s.generation == job.generation
            && s.requested_preference == Some(BackendPreference::Auto)
            && !cancel.load(Ordering::SeqCst)
        {
            let reason = format!(
                "CPU fallback after integrated GPU probe failed ({})",
                job.device_name
            );
            if let Some(loaded) = s.loaded.as_mut() {
                loaded.reason = reason.clone();
                let model = Some(loaded.model.clone());
                let backend = Some(loaded.backend);
                self.transition(
                    &mut s,
                    EngineTransition {
                        binary: job.binary.clone(),
                        state: "loaded",
                        model,
                        backend,
                        reason: Some(reason),
                    },
                );
            }
        }
    }

    fn apply_cpu_verdict(&self, job: &ProbeJob, reason: String, cancel: &AtomicBool) {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        let slot = self.slot(&job.binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        if s.generation != job.generation
            || s.requested_preference != Some(BackendPreference::Auto)
            || cancel.load(Ordering::SeqCst)
        {
            return;
        }
        if let Some(loaded) = s.loaded.as_mut() {
            loaded.reason = reason.clone();
            let model = Some(loaded.model.clone());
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
    }

    fn promote_staged_vulkan(
        &self,
        job: &ProbeJob,
        proc: TempProcess,
        staged_loaded: LoadedResult,
        entry: ProbeEntry,
        reason: String,
        cancel: &AtomicBool,
    ) -> bool {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        if self.waiting(&job.binary) {
            return true;
        }
        // Persist OUTSIDE the slot lock (R3-5, R3-6) while `probes.running`
        // keeps arriving requests on the warm CPU child.
        match ProbeCache::record_checked(&job.cache_path, entry, cancel) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                tracing::warn!(
                    path = %job.cache_path.display(),
                    error = %e,
                    "failed to save backend probe cache; keeping serving CPU engine"
                );
                self.record_terminal_failure(job, cancel);
                return false;
            }
        }
        // Keep the staged child across a brief foreground waiter instead of
        // discarding and re-running the benchmark (R3-6).
        let old_process = loop {
            if cancel.load(Ordering::SeqCst) {
                return false;
            }
            if self.waiting(&job.binary) {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            let slot = self.slot(&job.binary);
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            let still_current = !cancel.load(Ordering::SeqCst)
                && s.generation == job.generation
                && s.requested_preference == Some(BackendPreference::Auto)
                && s.process.as_mut().is_some_and(EngineProcess::alive);
            if !still_current {
                return false;
            }
            if self.waiting(&job.binary) {
                drop(s);
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            let model = Some(staged_loaded.model.clone());
            s.gpu_identity = Some((
                staged_loaded.device_kind.unwrap_or(DeviceKind::Integrated),
                staged_loaded.device_name.clone(),
                staged_loaded.reason.clone(),
            ));
            let old = s.process.replace(proc.into_inner());
            s.loaded = Some(staged_loaded);
            s.params = Some(job.orig_params.clone());
            s.warm = job.program != LLM_BINARY;
            s.generation += 1;
            self.transition(
                &mut s,
                EngineTransition {
                    binary: job.binary.clone(),
                    state: "loaded",
                    model,
                    backend: Some(Backend::Vulkan),
                    reason: Some(reason),
                },
            );
            break old;
        };
        if let Some(mut old) = old_process {
            let _ = old.call("unload", json!({}), &[], Duration::from_secs(2), |_| {});
            old.terminate();
        }
        false
    }
}
