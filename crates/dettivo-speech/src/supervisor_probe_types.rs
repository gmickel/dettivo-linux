//! Probe scheduling state, pre-load plan types, and job descriptors for
//! `supervisor_probe`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use dettivo_engine_proto::{Backend, LoadParams, LoadedResult};

use crate::probe_cache::ProbeKey;

pub(in crate::supervisor) struct ActiveWorker {
    pub key: ProbeKey,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
}

/// Coordinated probe scheduling state shared across slots and workers.
#[derive(Default)]
pub(in crate::supervisor) struct ProbeState {
    pub running: HashMap<String, ActiveWorker>,
    pub queued: HashMap<String, ProbeJob>,
    /// Keys whose probe failed terminally in this daemon lifetime.
    pub failed_cpu: HashSet<ProbeKey>,
    /// Worker thread handles joined during `Supervisor::shutdown()`.
    pub workers: Vec<JoinHandle<()>>,
    pub shutdown: bool,
}

impl ProbeState {
    pub(super) fn has_active_job(&self, binary: &str, key: &ProbeKey, generation: u64) -> bool {
        let running_match = self.running.get(binary).is_some_and(|w| {
            w.key == *key && w.generation == generation && !w.cancel.load(Ordering::SeqCst)
        });
        let queued_match = self
            .queued
            .get(binary)
            .is_some_and(|j| j.key == *key && j.generation == generation);
        running_match || queued_match
    }

    pub(super) fn prune_finished_workers(&mut self) {
        self.workers.retain(|h| !h.is_finished());
    }
}

/// Pre-load routing decision produced by `Supervisor::plan_auto_igpu`.
pub(in crate::supervisor) enum AutoPlan {
    Default,
    /// Cached verdict: applied as `loaded.reason` only when the actual load
    /// matches `expected_backend` (and `expected_device` for Vulkan, R3-10).
    Cached {
        expected_backend: Backend,
        expected_device: Option<String>,
        reason: String,
    },
    /// CPU-pinned reason (in-flight probe or in-memory terminal failure pin).
    PinnedCpu(String),
    ParkCpu {
        reason: String,
        job_template: Box<ProbeJobTemplate>,
    },
}

pub(in crate::supervisor) struct ProbeJobTemplate {
    pub binary: String,
    pub program: String,
    pub binary_path: PathBuf,
    pub orig_params: LoadParams,
    pub device_name: String,
    pub key: ProbeKey,
    pub cache_path: PathBuf,
}

impl AutoPlan {
    pub(in crate::supervisor) fn requires_cpu(&self) -> bool {
        matches!(self, Self::ParkCpu { .. })
    }

    pub(in crate::supervisor) fn starts_warm(&self) -> bool {
        matches!(self, Self::ParkCpu { .. })
    }

    /// Returns the reason override if and only if `loaded` actually matches
    /// the backend (and integrated device, for Vulkan) this plan expected.
    pub(in crate::supervisor) fn matching_reason(&self, loaded: &LoadedResult) -> Option<&str> {
        match self {
            Self::Default => None,
            Self::PinnedCpu(r) | Self::ParkCpu { reason: r, .. } => {
                (loaded.backend == Backend::Cpu).then_some(r.as_str())
            }
            Self::Cached {
                expected_backend,
                expected_device,
                reason,
            } => {
                if loaded.backend != *expected_backend {
                    return None;
                }
                if *expected_backend == Backend::Vulkan
                    && expected_device.as_deref() != loaded.device_name.as_deref()
                {
                    return None;
                }
                Some(reason.as_str())
            }
        }
    }

    pub(in crate::supervisor) fn into_probe_job(self, generation: u64) -> Option<ProbeJob> {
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
pub(in crate::supervisor) struct ProbeJob {
    pub binary: String,
    pub program: String,
    pub binary_path: PathBuf,
    pub orig_params: LoadParams,
    pub device_name: String,
    pub key: ProbeKey,
    pub cache_path: PathBuf,
    pub generation: u64,
}
