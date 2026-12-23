//! Automatic integrated-GPU vs CPU micro-probe coordination over the
//! supervisor.
//!
//! Discrete and hybrid discrete+integrated hosts never probe. Before loading
//! model weights under `backend = "auto"`, the supervisor queries the engine's
//! lightweight `devices` inventory. Only when every enumerated GPU is
//! integrated does the probe cache apply:
//! - Cached CPU winners load directly on CPU; cached Vulkan winners load
//!   normally on `auto`.
//! - Uncached integrated-only hosts load **CPU first** on the serving slot
//!   (zero Vulkan work, zero shader compile, zero Parakeet canary on the
//!   serving path) and schedule a background off-slot probe.
//! - When Vulkan clears the 15% margin, the worker stages and warms a serving
//!   Vulkan child off-slot with the full serving parameters, persists the
//!   cache entry, and atomically swaps it in only if the slot's load
//!   generation still matches and no real request is waiting.
//! - Terminal probe or cache-write failures pin the key to CPU in memory for
//!   the daemon's lifetime so subsequent requests never thrash on Vulkan.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dettivo_engine_proto::{Backend, BackendPreference, LoadParams, LoadedResult};
use serde_json::json;

use crate::engines::LLM_BINARY;
use crate::probe_cache::{self, ProbeCache, ProbeEntry, ProbeKey};
use crate::process::EngineProcess;
use crate::supervisor::{EngineTransition, Settings, Slot, Supervisor};

#[path = "supervisor_probe_exec.rs"]
mod exec;
use exec::{MeasureOutcome, TempProcess, integrated_only_device, query_devices, same_non_backend};

/// Coordinated probe scheduling state shared across slots and workers.
#[derive(Default)]
pub(super) struct ProbeState {
    running: HashSet<String>,
    queued: HashMap<String, ProbeJob>,
    /// Keys whose probe failed terminally in this daemon lifetime.
    failed_cpu: HashSet<ProbeKey>,
    /// Abort flags for active ephemeral probe processes (flipped on shutdown).
    cancels: HashMap<String, Arc<AtomicBool>>,
    shutdown: bool,
}

/// Pre-load routing decision produced by `Supervisor::plan_auto_igpu`.
pub(super) enum AutoPlan {
    Default,
    Reason(String),
    ParkCpu {
        reason: String,
        job_template: Box<ProbeJobTemplate>,
    },
}

pub(super) struct ProbeJobTemplate {
    binary: String,
    program: String,
    binary_path: PathBuf,
    orig_params: LoadParams,
    device_name: String,
    key: ProbeKey,
    cache_path: PathBuf,
}

impl AutoPlan {
    pub(super) fn requires_cpu(&self) -> bool {
        matches!(self, Self::ParkCpu { .. })
    }

    pub(super) fn starts_warm(&self) -> bool {
        matches!(self, Self::ParkCpu { .. })
    }

    pub(super) fn reason_override(&self) -> Option<&str> {
        match self {
            Self::Default => None,
            Self::Reason(r) | Self::ParkCpu { reason: r, .. } => Some(r.as_str()),
        }
    }

    pub(super) fn into_probe_job(self, generation: u64) -> Option<ProbeJob> {
        match self {
            Self::ParkCpu { job_template, .. } => Some(ProbeJob {
                binary: job_template.binary,
                program: job_template.program,
                binary_path: job_template.binary_path,
                orig_params: job_template.orig_params,
                device_name: job_template.device_name,
                key: job_template.key,
                cache_path: job_template.cache_path,
                generation,
            }),
            _ => None,
        }
    }
}

/// A queued integrated-GPU probe waiting to run off the serving slot.
#[derive(Debug, Clone)]
pub(super) struct ProbeJob {
    pub binary: String,
    pub program: String,
    pub binary_path: PathBuf,
    pub orig_params: LoadParams,
    pub device_name: String,
    pub key: ProbeKey,
    pub cache_path: PathBuf,
    pub generation: u64,
}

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
            None => {
                let inv = query_devices(s.process.as_mut().expect("spawned"));
                s.devices_inventory = Some(inv.clone());
                inv
            }
        };
        // Only integrated-GPU-only hosts are eligible (R2-6): if any discrete
        // GPU is present, never probe or pin to CPU.
        let Some(device_name) = integrated_only_device(&devices) else {
            return AutoPlan::Default;
        };
        let key = probe_cache::current_key(
            program,
            Some(&binary_path),
            &orig_params.model,
            &device_name,
        );
        if let Some(entry) = ProbeCache::load(&cache_path).get(&key) {
            if entry.winner == Backend::Cpu {
                params.backend_preference = BackendPreference::Cpu;
            }
            return AutoPlan::Reason(probe_cache::format_reason(entry));
        }
        {
            let probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            if probes.failed_cpu.contains(&key) {
                params.backend_preference = BackendPreference::Cpu;
                return AutoPlan::Reason(format!(
                    "CPU fallback after integrated GPU probe failed ({device_name})"
                ));
            }
            let active = probes.running.contains(binary) || probes.queued.contains_key(binary);
            if active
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
                    .map(|l| AutoPlan::Reason(l.reason.clone()))
                    .unwrap_or(AutoPlan::Default);
            }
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
        if let Some(cancel) = probes.cancels.get(binary) {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn shutdown_probes(&self) {
        let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
        probes.shutdown = true;
        probes.queued.clear();
        for cancel in probes.cancels.values() {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Spawns a background worker for any queued integrated-GPU probe on
    /// `binary`, if none is running and no real request is waiting.
    pub fn spawn_pending_probe(self: &Arc<Self>, binary: &str) {
        let claim = {
            let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            if probes.shutdown || probes.running.contains(binary) || self.waiting(binary) {
                return;
            }
            let Some(job) = probes.queued.remove(binary) else {
                return;
            };
            let cancel = Arc::new(AtomicBool::new(false));
            probes.running.insert(binary.to_string());
            probes
                .cancels
                .insert(binary.to_string(), Arc::clone(&cancel));
            (job, cancel)
        };
        let (job, cancel) = claim;
        let sup = Arc::clone(self);
        let name = format!("backend-probe-{}", job.binary);
        if std::thread::Builder::new()
            .name(name)
            .spawn(move || sup.probe_worker_loop(job, cancel))
            .is_err()
        {
            let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            probes.running.remove(binary);
            probes.cancels.remove(binary);
        }
    }

    fn probe_worker_loop(self: Arc<Self>, mut job: ProbeJob, mut cancel: Arc<AtomicBool>) {
        loop {
            let requeue = self.run_probe_once(&job, &cancel);
            // Release running marker and check for immediately runnable queued
            // work under one mutex acquisition so request completion can never
            // strand a yielding probe (R2-4).
            let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            let binary = job.binary.clone();
            if requeue && !probes.shutdown {
                probes.queued.entry(binary.clone()).or_insert(job);
            }
            if !probes.shutdown
                && !self.waiting(&binary)
                && let Some(next_job) = probes.queued.remove(&binary)
            {
                let next_cancel = Arc::new(AtomicBool::new(false));
                probes.cancels.insert(binary, Arc::clone(&next_cancel));
                job = next_job;
                cancel = next_cancel;
                continue;
            }
            probes.running.remove(&binary);
            probes.cancels.remove(&binary);
            return;
        }
    }

    fn run_probe_once(&self, job: &ProbeJob, cancel: &AtomicBool) -> bool {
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
                MeasureOutcome::Failed => {
                    self.record_terminal_failure(job);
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
                if let Err(e) = ProbeCache::record(&job.cache_path, entry) {
                    tracing::warn!(
                        path = %job.cache_path.display(),
                        error = %e,
                        "failed to save backend probe cache; keeping CPU"
                    );
                    self.record_terminal_failure(job);
                    return false;
                }
                self.apply_cpu_verdict(job, reason);
                false
            }
            Backend::Vulkan | Backend::Cuda => {
                match self.stage_vulkan_candidate(job, &mut proc, settings.load_timeout, cancel) {
                    Ok(Some(mut staged_loaded)) => {
                        staged_loaded.reason = reason.clone();
                        self.promote_staged_vulkan(job, proc, staged_loaded, entry, reason)
                    }
                    Ok(None) => true,
                    Err(why) => {
                        tracing::warn!(
                            engine = %job.binary,
                            why = %why,
                            "off-slot Vulkan staging failed; keeping serving CPU engine"
                        );
                        self.record_terminal_failure(job);
                        false
                    }
                }
            }
        }
    }

    fn record_terminal_failure(&self, job: &ProbeJob) {
        {
            let mut probes = self.probes.lock().unwrap_or_else(|p| p.into_inner());
            if probes.shutdown {
                return;
            }
            probes.failed_cpu.insert(job.key.clone());
        }
        let slot = self.slot(&job.binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        if s.generation == job.generation && s.requested_preference == Some(BackendPreference::Auto)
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

    fn apply_cpu_verdict(&self, job: &ProbeJob, reason: String) {
        let slot = self.slot(&job.binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        if s.generation != job.generation || s.requested_preference != Some(BackendPreference::Auto)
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
    ) -> bool {
        let old_process = {
            let slot = self.slot(&job.binary);
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            let still_current = s.generation == job.generation
                && s.requested_preference == Some(BackendPreference::Auto)
                && s.process.as_mut().is_some_and(EngineProcess::alive);
            if !still_current {
                return false;
            }
            if self.waiting(&job.binary) {
                return true;
            }
            if let Err(e) = ProbeCache::record(&job.cache_path, entry) {
                tracing::warn!(
                    path = %job.cache_path.display(),
                    error = %e,
                    "failed to save backend probe cache; keeping serving CPU engine"
                );
                drop(s);
                self.record_terminal_failure(job);
                return false;
            }
            let model = Some(staged_loaded.model.clone());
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
            old
        };
        if let Some(mut old) = old_process {
            let _ = old.call("unload", json!({}), &[], Duration::from_secs(2), |_| {});
            old.terminate();
        }
        false
    }
}
