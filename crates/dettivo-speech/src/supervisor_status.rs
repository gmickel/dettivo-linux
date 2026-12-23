//! Status snapshots remain readable while an engine's request lock is held.

use dettivo_engine_proto::Backend;

use super::{EngineStatus, EngineTransition, Slot, Supervisor};
use crate::process::{EngineProcess, find_binary};

impl Supervisor {
    /// Records that a loaded engine moved itself to `backend` (the
    /// language model's in-process CPU fallback), so status, doctor and
    /// the tier stop reporting the backend it was loaded on.
    pub fn note_backend(&self, binary: &str, backend: Backend, reason: &str) {
        let slot = self.slot(binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        self.set_backend(&mut s, binary, backend, reason);
    }

    /// `note_backend` on a slot already locked.
    pub(super) fn set_backend(&self, s: &mut Slot, binary: &str, backend: Backend, reason: &str) {
        let Some(loaded) = s.loaded.as_mut().filter(|l| l.backend != backend) else {
            return;
        };
        loaded.backend = backend;
        if backend == Backend::Cpu {
            loaded.device_kind = Some(dettivo_engine_proto::DeviceKind::Cpu);
            loaded.device_name = None;
        }
        loaded.reason = format!("{}; {reason}", loaded.reason);
        let transition = EngineTransition {
            binary: binary.to_string(),
            state: "loaded",
            model: Some(loaded.model.clone()),
            backend: Some(backend),
            reason: Some(loaded.reason.clone()),
        };
        self.transition(s, transition);
    }

    pub(super) fn remember(&self, binary: &str, slot: &mut Slot) -> EngineStatus {
        let running = slot.process.as_mut().is_some_and(EngineProcess::alive);
        let status = EngineStatus {
            binary: binary.to_string(),
            path: slot.process.as_ref().map(|p| p.binary.clone()),
            running,
            model: slot.loaded.as_ref().map(|l| l.model.clone()),
            backend: slot.loaded.as_ref().map(|l| l.backend),
            reason: slot.loaded.as_ref().map(|l| l.reason.clone()),
            device_kind: slot.loaded.as_ref().and_then(|l| l.device_kind),
            device_name: slot.loaded.as_ref().and_then(|l| l.device_name.clone()),
            lora: slot.params.as_ref().and_then(|p| p.lora.clone()),
            crashes: slot.crashes,
            degraded: slot.crashes >= 3,
            warm: slot.warm && slot.loaded.is_some(),
            memory_bytes: running
                .then(|| slot.process.as_ref().and_then(EngineProcess::memory_bytes))
                .flatten(),
        };
        self.snapshots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(binary.to_string(), status.clone());
        status
    }

    /// Status per known engine, using the last transition while it is busy.
    pub fn status(&self, binaries: &[&str]) -> Vec<EngineStatus> {
        let settings = self.settings();
        binaries
            .iter()
            .map(|binary| {
                let path = find_binary(binary, settings.directory.as_deref()).ok();
                let slot = self
                    .slots
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(*binary)
                    .cloned();
                let snapshot = slot.and_then(|slot| {
                    if let Ok(mut s) = slot.try_lock() {
                        Some(self.remember(binary, &mut s))
                    } else {
                        self.snapshots
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .get(*binary)
                            .cloned()
                    }
                });
                let mut status = snapshot.unwrap_or_else(|| EngineStatus {
                    binary: binary.to_string(),
                    path: None,
                    running: false,
                    model: None,
                    backend: None,
                    reason: None,
                    device_kind: None,
                    device_name: None,
                    lora: None,
                    crashes: 0,
                    degraded: false,
                    warm: false,
                    memory_bytes: None,
                });
                status.path = path;
                status
            })
            .collect()
    }

    /// The hardware tier (S-16) from the override and the engines that
    /// have loaded.
    pub fn tier(&self, binaries: &[&str]) -> crate::tier::TierReport {
        let loaded: Vec<crate::tier::LoadedEngine> = self
            .status(binaries)
            .into_iter()
            .filter(|s| s.running)
            .filter_map(|s| {
                Some(crate::tier::LoadedEngine {
                    binary: s.binary,
                    backend: s.backend?,
                    reason: s.reason.unwrap_or_default(),
                })
            })
            .collect();
        crate::tier::detect(self.force_cpu(), &loaded)
    }
}
