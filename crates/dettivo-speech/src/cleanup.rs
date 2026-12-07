//! The dictation cleanup tagger over the supervisor (ADR 0110): one
//! `tag` per batch of atoms on the CPU, bounded by the caller's timeout,
//! with the speech engines' slot mechanics (spawn on first need,
//! `stt_idle_seconds` reaping, crashes recorded with backoff, degraded
//! after three). A tag takes tens of milliseconds, so one that outlives
//! its timeout means a stuck process, which is terminated so the next
//! request starts a fresh one.

use std::sync::Arc;
use std::time::Instant;

use dettivo_engine_proto::{BackendPreference, LoadParams, TagParams, TagResult};
use serde_json::Value;

use crate::EngineError;
use crate::engines::CLEANUP_BINARY;
use crate::supervisor::{EngineStatus, Supervisor};

/// The cleanup engine for one model directory.
#[derive(Clone)]
pub struct CleanupEngine {
    supervisor: Arc<Supervisor>,
    model_dir: String,
}

impl CleanupEngine {
    /// The engine over `supervisor` for the model set under `model_dir`.
    pub fn new(supervisor: Arc<Supervisor>, model_dir: String) -> Self {
        Self {
            supervisor,
            model_dir,
        }
    }

    /// The model directory this engine loads.
    pub fn model_dir(&self) -> &str {
        &self.model_dir
    }

    fn load_params(&self) -> LoadParams {
        LoadParams {
            model: self.model_dir.clone(),
            backend_preference: BackendPreference::Cpu,
            vad_model: None,
            context_length: None,
            lora: None,
            threads: None,
        }
    }

    /// Loads the model so the first take is fast; never downloads.
    pub fn preload(&self) -> Result<(), EngineError> {
        self.supervisor
            .with_engine_load(CLEANUP_BINARY, self.load_params(), |_, _| Ok(()))
    }

    /// Tags one batch by `deadline`. A tag whose deadline passed while it
    /// waited for the engine or its load is not sent: its take has already
    /// run the rules, and a live take may be waiting behind it.
    pub fn tag(&self, params: &TagParams, deadline: Instant) -> Result<TagResult, EngineError> {
        self.supervisor
            .with_engine_load(CLEANUP_BINARY, self.load_params(), |process, _| {
                let timeout = deadline.saturating_duration_since(Instant::now());
                if timeout.is_zero() {
                    // Cancelled leaves the process alone; a transport
                    // error would discard a healthy engine.
                    return Err(EngineError::Cancelled);
                }
                let value = process.call(
                    "tag",
                    serde_json::to_value(params).unwrap_or(Value::Null),
                    &[],
                    timeout,
                    |_| {},
                );
                match value {
                    Ok(v) => serde_json::from_value(v)
                        .map_err(|e| EngineError::Transport(format!("tag response: {e}"))),
                    Err(EngineError::Transport(detail)) if detail.contains("no response") => {
                        tracing::warn!("the cleanup tagger did not answer in time; terminating it");
                        process.terminate();
                        Err(EngineError::Transport(detail))
                    }
                    Err(e) => Err(e),
                }
            })
    }

    /// The supervisor's row for the engine (found, running, crashes).
    pub fn status(&self) -> EngineStatus {
        self.supervisor
            .status(&[CLEANUP_BINARY])
            .into_iter()
            .next()
            .expect("one row per binary asked for")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_names_the_directory_on_the_cpu() {
        let engine = CleanupEngine::new(
            Supervisor::new(Default::default()),
            "/models/cleanup/dettivo-cleanup-v1".into(),
        );
        let load = engine.load_params();
        assert_eq!(load.model, "/models/cleanup/dettivo-cleanup-v1");
        assert_eq!(load.backend_preference, BackendPreference::Cpu);
        assert_eq!(engine.status().binary, CLEANUP_BINARY);
        assert_eq!(engine.model_dir(), "/models/cleanup/dettivo-cleanup-v1");
    }
}
