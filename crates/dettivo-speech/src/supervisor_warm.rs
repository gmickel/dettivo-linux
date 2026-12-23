//! The warm-up after a load (ADR 0084): a freshly loaded speech engine
//! compiles its GPU kernels on its first inference, so a preload runs one
//! silent `recognize` before the first real take. A model on the CPU
//! backend compiles nothing and is warm once loaded. The warm-up is skipped
//! when the engine recognised within `WARM_UP_SKIP` or a real request is
//! waiting; a real request that asked first runs first and warms the
//! engine itself.

use std::time::{Duration, Instant};

use dettivo_engine_proto::{
    Backend, BackendPreference, GenerateResult, LoadParams, RecognizeResult,
};

use super::{EngineTransition, LlmLoad, Slot, Supervisor};
use crate::EngineError;
use crate::process::EngineProcess;

/// No warm-up when the engine recognised this recently.
pub const WARM_UP_SKIP: Duration = Duration::from_secs(60);

/// Why an inference's backend differs from the one the model loaded on.
const INFERENCE_FALLBACK: &str = "the GPU had no room for an inference, CPU fallback";

/// A real request on one engine, counted from the moment it asks until it
/// finishes; a warm-up does not start while one is counted.
pub struct RequestGuard<'a> {
    supervisor: &'a Supervisor,
    binary: String,
}

impl Drop for RequestGuard<'_> {
    fn drop(&mut self) {
        let mut pending = self
            .supervisor
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(n) = pending.get_mut(&self.binary) {
            *n = n.saturating_sub(1);
        }
    }
}

impl Supervisor {
    /// Counts a real request on `binary` until the guard drops.
    pub fn begin_request(&self, binary: &str) -> RequestGuard<'_> {
        *self
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(binary.to_string())
            .or_default() += 1;
        RequestGuard {
            supervisor: self,
            binary: binary.to_string(),
        }
    }

    pub(super) fn waiting(&self, binary: &str) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(binary)
            .is_some_and(|n| *n > 0)
    }

    /// Runs `run` (the silent `recognize`) against `binary`'s loaded model
    /// unless it is already warm, recognised within `WARM_UP_SKIP`, has no
    /// model loaded, or a real request is waiting. A model loaded on the
    /// CPU is marked warm without it. Never loads or spawns.
    /// The backend `run` reports the inference ran on is recorded with the
    /// warmth while the slot is still locked, so neither lands on a load
    /// that follows. Returns how long the warm-up took, `None` when skipped.
    pub fn warm_up(
        &self,
        binary: &str,
        run: impl FnOnce(&mut EngineProcess) -> Result<Option<Backend>, EngineError>,
    ) -> Result<Option<Duration>, EngineError> {
        let settings = self.settings();
        let slot = self.slot(binary);
        let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
        let recent = s
            .last_recognized
            .is_some_and(|t| t.elapsed() < WARM_UP_SKIP);
        let alive = s.process.as_mut().is_some_and(EngineProcess::alive);
        // The CPU compiles nothing on a first inference: its first take
        // costs what a warm one does, so it is warm without the silent
        // inference a take would wait behind (ADR 0084).
        if alive && s.loaded.as_ref().is_some_and(|l| l.backend == Backend::Cpu) {
            self.mark_warm(&mut s, binary);
            self.remember(binary, &mut s);
            return Ok(None);
        }
        let params = s
            .params
            .clone()
            .filter(|_| alive && s.loaded.is_some() && !s.warm && !recent);
        let Some(params) = params else {
            return Ok(None);
        };
        if self.waiting(binary) {
            return Ok(None);
        }
        let started = Instant::now();
        // The loaded parameters themselves, so `with_locked` never reloads.
        let pref = s.requested_preference.unwrap_or(params.backend_preference);
        let result = self.with_locked(
            (binary, binary),
            params.clone(),
            &params,
            pref,
            &settings,
            &mut s,
            |p, _| run(p),
        );
        let took = started.elapsed();
        let outcome = result.map(|backend| {
            self.inferred(&mut s, binary, backend);
            Some(took)
        });
        self.remember(binary, &mut s);
        outcome
    }

    /// Runs a language-model generation on `binary` and records any in-process
    /// CPU fallback while the slot lock is still held so an earlier CPU
    /// response can never relabel a subsequently promoted Vulkan child.
    pub fn generate_on(
        &self,
        binary: &str,
        model: &str,
        backend_preference: BackendPreference,
        llm: LlmLoad,
        f: impl FnOnce(&mut EngineProcess) -> Result<GenerateResult, EngineError>,
    ) -> Result<GenerateResult, EngineError> {
        let params = LoadParams {
            model: model.to_string(),
            backend_preference,
            vad_model: None,
            context_length: llm.context_length,
            lora: llm.lora,
            threads: None,
        };
        self.with_slot_then(
            binary,
            binary,
            params,
            |p, _| f(p),
            |sup, s, result| {
                sup.set_backend(
                    s,
                    binary,
                    result.backend,
                    "the GPU had no room for a generation, CPU fallback",
                );
            },
        )
    }

    /// A real recognition on `binary` with `params` loaded: `f` runs the
    /// take, and what it proves (the engine recognised just now, its model
    /// is warm, the backend the result reports) is recorded while the slot
    /// is still locked, so a load that follows the take never inherits it.
    pub fn recognize_on(
        &self,
        binary: &str,
        params: LoadParams,
        f: impl FnOnce(&mut EngineProcess) -> Result<RecognizeResult, EngineError>,
    ) -> Result<RecognizeResult, EngineError> {
        self.with_slot_then(
            binary,
            binary,
            params,
            |p, _| f(p),
            |sup, s, result| {
                s.last_recognized = Some(Instant::now());
                sup.inferred(s, binary, Some(result.backend));
            },
        )
    }

    /// The loaded model ran an inference on `backend`: an engine moves
    /// itself to the CPU when the GPU has no room for one (ADR 0080), and
    /// its compiled kernels make it warm.
    fn inferred(&self, s: &mut Slot, binary: &str, backend: Option<Backend>) {
        if let Some(backend) = backend {
            self.set_backend(s, binary, backend, INFERENCE_FALLBACK);
        }
        self.mark_warm(s, binary);
    }

    fn mark_warm(&self, s: &mut Slot, binary: &str) {
        if s.warm {
            return;
        }
        let Some(loaded) = s.loaded.as_ref() else {
            return;
        };
        s.warm = true;
        let transition = EngineTransition {
            binary: binary.to_string(),
            state: "warm",
            model: Some(loaded.model.clone()),
            backend: Some(loaded.backend),
            reason: None,
        };
        self.transition(s, transition);
    }
}
