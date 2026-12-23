//! Status snapshots remain readable while an engine's request lock is held.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use dettivo_engine_proto::Backend;
use serde_json::json;

use super::{EngineStatus, EngineTransition, LLM_BINARY, Slot, Supervisor};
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
            loaded.reason = format!("{}; {reason}", loaded.reason);
        } else if let Some((kind, name, orig_reason)) = s.gpu_identity.as_ref() {
            loaded.device_kind = Some(*kind);
            loaded.device_name = name.clone();
            loaded.reason = orig_reason.clone();
        } else {
            loaded.reason = format!("{}; {reason}", loaded.reason);
        }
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
            preference: slot.requested_preference,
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
                    preference: None,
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

    /// Stops every engine (daemon shutdown).
    pub fn shutdown(&self) {
        self.shutdown_probes();
        for (_, slot) in self.slots.lock().unwrap_or_else(|p| p.into_inner()).drain() {
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(mut p) = s.process.take() {
                p.terminate();
            }
        }
        self.snapshots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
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

    /// Unloads and terminates engines idle longer than their timeout
    /// (`llm_idle` for the language model engine, `stt_idle` for the
    /// rest); call it periodically. Returns how many were stopped. An
    /// engine that does not answer `unload` is terminated all the same,
    /// and the log says so.
    pub fn reap_idle(&self) -> usize {
        let settings = self.settings();
        let slots: Vec<(String, Arc<Mutex<Slot>>)> = self
            .slots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut stopped = 0;
        for (binary, slot) in slots {
            let Ok(mut s) = slot.try_lock() else {
                continue;
            };
            let idle = s
                .process
                .as_ref()
                .map(|p| p.last_used.elapsed())
                .unwrap_or(Duration::ZERO);
            let limit = if binary == LLM_BINARY {
                settings.llm_idle
            } else {
                settings.stt_idle
            };
            if s.process.is_some() && idle >= limit {
                tracing::info!(
                    engine = binary,
                    idle_seconds = idle.as_secs(),
                    "unloading idle engine"
                );
                if let Some(mut p) = s.process.take() {
                    if let Err(e) = p.call("unload", json!({}), &[], Duration::from_secs(5), |_| {})
                    {
                        tracing::warn!(engine = binary, error = %e, "engine ignored unload; terminating it");
                    }
                    p.terminate();
                }
                s.loaded = None;
                s.params = None;
                s.requested_preference = None;
                s.devices_inventory = None;
                s.gpu_identity = None;
                s.generation += 1;
                s.fallback.clear();
                self.cancel_slot_probe(&binary);
                stopped += 1;
                self.transition(
                    &mut s,
                    EngineTransition {
                        binary: binary.clone(),
                        state: "unloaded",
                        model: None,
                        backend: None,
                        reason: Some(format!("idle for {} s", idle.as_secs())),
                    },
                );
            }
        }
        stopped
    }

    /// Runs `f` against `binary`'s process when one is alive and not
    /// serving a request right now; `None` when it is not running, `Busy`
    /// when a request holds it.
    pub fn with_running<T>(
        &self,
        binary: &str,
        f: impl FnOnce(&mut EngineProcess) -> T,
    ) -> Option<Result<T, crate::EngineError>> {
        let slot = self
            .slots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(binary)
            .cloned()?;
        let Ok(mut s) = slot.try_lock() else {
            return Some(Err(crate::EngineError::Busy));
        };
        let process = s.process.as_mut()?;
        if !process.alive() {
            return None;
        }
        Some(Ok(f(process)))
    }
}
