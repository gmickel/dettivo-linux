//! Off-slot probe execution, staging, and device-inventory helpers for
//! `supervisor_probe`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dettivo_engine_proto::{
    Backend, BackendPreference, DeviceInfo, DeviceKind, DevicesResult, GenerateParams, LoadParams,
    LoadedResult, PromptProfile, RecognizeParams, warm_up,
};
use serde_json::{Value, json};

use super::ProbeJob;
use crate::EngineError;
use crate::engines::LLM_BINARY;
use crate::probe_clip::{LLM_PROBE_MAX_TOKENS, LLM_PROBE_PROMPT, speech_pcm16k};
use crate::process::EngineProcess;
use crate::supervisor::Supervisor;

const DEVICES_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_PASS_TIMEOUT: Duration = Duration::from_secs(45);
const LLM_PROBE_CONTEXT_LENGTH: u32 = 1024;

/// Ephemeral child process; terminates cleanly unless promoted via `into_inner`.
/// When `cancel` is set, kills and reaps immediately without spending up to 4 s
/// on graceful unload/exit (R3-8).
pub(super) struct TempProcess {
    proc: Option<EngineProcess>,
    cancel: Arc<AtomicBool>,
}

impl TempProcess {
    pub(super) fn new(p: EngineProcess, cancel: Arc<AtomicBool>) -> Self {
        Self {
            proc: Some(p),
            cancel,
        }
    }

    pub(super) fn as_mut(&mut self) -> &mut EngineProcess {
        self.proc.as_mut().expect("temp process still owned")
    }

    pub(super) fn into_inner(mut self) -> EngineProcess {
        self.proc.take().expect("temp process still owned")
    }
}

impl Drop for TempProcess {
    fn drop(&mut self) {
        if let Some(mut proc) = self.proc.take() {
            // Closing stdin triggers clean EOF exit on every Dettivo engine
            // without a blocking `unload` RPC, and switches to `kill_now()`
            // within 20 ms if `cancel` flips true mid-exit (R3-8).
            proc.terminate_abortable(&self.cancel);
        }
    }
}

pub(super) enum MeasureOutcome {
    Measured {
        cpu_ms: f64,
        vulkan_ms: f64,
        proc: TempProcess,
    },
    Yielded,
    Cancelled,
    Failed,
}

pub(super) enum StageOutcome {
    Staged(LoadedResult),
    Yielded,
    Cancelled,
    Failed(String),
}

impl Supervisor {
    pub(super) fn measure_ephemeral(
        &self,
        job: &ProbeJob,
        load_timeout: Duration,
        cancel: &Arc<AtomicBool>,
    ) -> MeasureOutcome {
        if cancel.load(Ordering::SeqCst) {
            return MeasureOutcome::Cancelled;
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        let mut proc = match EngineProcess::spawn(&job.binary_path, false) {
            Ok(p) => TempProcess::new(p, Arc::clone(cancel)),
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe spawn failed");
                return MeasureOutcome::Failed;
            }
        };
        let inv = match query_devices_abortable(proc.as_mut(), cancel) {
            Ok(devs) => devs,
            Err(EngineError::Cancelled) => return MeasureOutcome::Cancelled,
            Err(_) => Vec::new(),
        };
        if integrated_only_device(&inv).as_deref() != Some(job.device_name.as_str()) {
            tracing::warn!(engine = %job.binary, "probe device inventory changed; aborting probe");
            return MeasureOutcome::Failed;
        }
        let mut vk_params = job.orig_params.clone();
        if job.program == LLM_BINARY {
            vk_params.context_length = Some(LLM_PROBE_CONTEXT_LENGTH);
        }
        let vk_loaded = match load_abortable(proc.as_mut(), &vk_params, load_timeout, cancel) {
            Ok(l) => l,
            Err(EngineError::Cancelled) => return MeasureOutcome::Cancelled,
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan load failed; keeping CPU");
                return MeasureOutcome::Failed;
            }
        };
        if vk_loaded.backend != Backend::Vulkan
            || vk_loaded.device_kind != Some(DeviceKind::Integrated)
            || vk_loaded.device_name.as_deref() != Some(job.device_name.as_str())
        {
            return MeasureOutcome::Failed;
        }
        if cancel.load(Ordering::SeqCst) {
            return MeasureOutcome::Cancelled;
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        // Pass 1: unmeasured Vulkan warm-up at the exact probe shape.
        match run_probe_pass(&job.program, proc.as_mut(), Backend::Vulkan, cancel) {
            Ok(()) => {}
            Err(EngineError::Cancelled) => return MeasureOutcome::Cancelled,
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan warm-up failed; keeping CPU");
                return MeasureOutcome::Failed;
            }
        }
        if cancel.load(Ordering::SeqCst) {
            return MeasureOutcome::Cancelled;
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        // Pass 2: timed steady-state Vulkan pass.
        let t_vk = Instant::now();
        match run_probe_pass(&job.program, proc.as_mut(), Backend::Vulkan, cancel) {
            Ok(()) => {}
            Err(EngineError::Cancelled) => return MeasureOutcome::Cancelled,
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan pass failed; keeping CPU");
                return MeasureOutcome::Failed;
            }
        }
        let vulkan_ms = t_vk.elapsed().as_secs_f64() * 1000.0;
        if cancel.load(Ordering::SeqCst) {
            return MeasureOutcome::Cancelled;
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        // Pass 3: reload ephemeral process on CPU and time one pass.
        let cpu_params = LoadParams {
            backend_preference: BackendPreference::Cpu,
            ..vk_params
        };
        match load_abortable(proc.as_mut(), &cpu_params, load_timeout, cancel) {
            Ok(l) if l.backend == Backend::Cpu => {}
            Ok(_) => {
                tracing::warn!(engine = %job.binary, "probe CPU load did not land on CPU");
                return MeasureOutcome::Failed;
            }
            Err(EngineError::Cancelled) => return MeasureOutcome::Cancelled,
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe CPU load failed");
                return MeasureOutcome::Failed;
            }
        }
        if cancel.load(Ordering::SeqCst) {
            return MeasureOutcome::Cancelled;
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        let t_cpu = Instant::now();
        match run_probe_pass(&job.program, proc.as_mut(), Backend::Cpu, cancel) {
            Ok(()) => {}
            Err(EngineError::Cancelled) => return MeasureOutcome::Cancelled,
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe CPU pass failed");
                return MeasureOutcome::Failed;
            }
        }
        let cpu_ms = t_cpu.elapsed().as_secs_f64() * 1000.0;
        MeasureOutcome::Measured {
            cpu_ms,
            vulkan_ms,
            proc,
        }
    }

    pub(super) fn stage_vulkan_candidate(
        &self,
        job: &ProbeJob,
        proc: &mut TempProcess,
        load_timeout: Duration,
        cancel: &AtomicBool,
    ) -> StageOutcome {
        if cancel.load(Ordering::SeqCst) {
            return StageOutcome::Cancelled;
        }
        if self.waiting(&job.binary) {
            return StageOutcome::Yielded;
        }
        let loaded = match load_abortable(proc.as_mut(), &job.orig_params, load_timeout, cancel) {
            Ok(l) => l,
            Err(EngineError::Cancelled) => return StageOutcome::Cancelled,
            Err(e) => return StageOutcome::Failed(format!("staging Vulkan load failed: {e}")),
        };
        if loaded.backend != Backend::Vulkan
            || loaded.device_kind != Some(DeviceKind::Integrated)
            || loaded.device_name.as_deref() != Some(job.device_name.as_str())
        {
            return StageOutcome::Failed(format!(
                "staging load landed on {:?}/{:?} instead of integrated Vulkan ({})",
                loaded.backend, loaded.device_name, job.device_name
            ));
        }
        if cancel.load(Ordering::SeqCst) {
            return StageOutcome::Cancelled;
        }
        if self.waiting(&job.binary) {
            return StageOutcome::Yielded;
        }
        if job.program == LLM_BINARY {
            // R3-7: validate one token at the full serving `context_length` so
            // KV-cache allocation on Vulkan is proved before persisting/promoting.
            let params = GenerateParams {
                prompt_profile: PromptProfile::Raw,
                system: None,
                user: "ok".into(),
                max_tokens: 1,
                temperature: 0.0,
                stop: Vec::new(),
            };
            match proc.as_mut().call_abortable(
                "generate",
                serde_json::to_value(&params).unwrap_or(Value::Null),
                &[],
                PROBE_PASS_TIMEOUT,
                cancel,
                |_| {},
            ) {
                Ok(v) => {
                    if let Err(e) = verify_pass_backend(&v, Backend::Vulkan) {
                        return StageOutcome::Failed(format!(
                            "staging LLM context validation fell back: {e}"
                        ));
                    }
                }
                Err(EngineError::Cancelled) => return StageOutcome::Cancelled,
                Err(e) => {
                    return StageOutcome::Failed(format!(
                        "staging LLM context validation failed: {e}"
                    ));
                }
            }
        } else {
            let silence = vec![0i16; warm_up::samples(&job.program)];
            let pcm = dettivo_engine_proto::pcm_to_bytes(&silence);
            let params = RecognizeParams {
                language: "en".into(),
                prompt: None,
                timestamps: false,
                vocabulary: None,
            };
            match proc.as_mut().call_abortable(
                "recognize",
                serde_json::to_value(&params).unwrap_or(Value::Null),
                &[&pcm],
                Duration::from_secs(90),
                cancel,
                |_| {},
            ) {
                Ok(v) => {
                    if let Err(e) = verify_pass_backend(&v, Backend::Vulkan) {
                        return StageOutcome::Failed(format!("staging warm-up fell back: {e}"));
                    }
                }
                Err(EngineError::Cancelled) => return StageOutcome::Cancelled,
                Err(e) => return StageOutcome::Failed(format!("staging warm-up failed: {e}")),
            }
        }
        StageOutcome::Staged(loaded)
    }
}

/// Queries the child process's ranked GPU inventory without loading weights.
/// Returns `Some(devices)` when the child answered or explicitly rejected the
/// unknown `devices` request (`bad_request` on an older engine binary), and
/// `None` on a transient timeout or transport error so the caller does not
/// cache an empty inventory and disable iGPU parking.
pub(super) fn query_devices(process: &mut EngineProcess) -> Option<Vec<DeviceInfo>> {
    decode_devices_result(process.call("devices", json!({}), &[], DEVICES_TIMEOUT, |_| {}))
}

fn decode_devices_result(res: Result<Value, EngineError>) -> Option<Vec<DeviceInfo>> {
    match res {
        Ok(v) if v.get("devices").is_some_and(Value::is_array) => {
            serde_json::from_value::<DevicesResult>(v)
                .ok()
                .map(|r| r.devices)
        }
        Ok(_) => {
            tracing::warn!("devices query returned malformed payload; skipping inventory cache");
            None
        }
        Err(EngineError::Engine { code, .. }) if code == "bad_request" => Some(Vec::new()),
        Err(e) => {
            tracing::warn!(error = %e, "devices query failed; skipping inventory cache");
            None
        }
    }
}

fn query_devices_abortable(
    process: &mut EngineProcess,
    abort: &AtomicBool,
) -> Result<Vec<DeviceInfo>, EngineError> {
    let v = process.call_abortable("devices", json!({}), &[], DEVICES_TIMEOUT, abort, |_| {})?;
    Ok(serde_json::from_value::<DevicesResult>(v)
        .map(|r| r.devices)
        .unwrap_or_default())
}

pub(super) fn integrated_only_device(devices: &[DeviceInfo]) -> Option<String> {
    if devices.is_empty() || devices.iter().any(|d| d.kind != DeviceKind::Integrated) {
        return None;
    }
    Some(devices[0].name.clone())
}

pub(super) fn same_non_backend(a: &LoadParams, b: &LoadParams) -> bool {
    a.model == b.model
        && a.vad_model == b.vad_model
        && a.context_length == b.context_length
        && a.lora == b.lora
        && a.threads == b.threads
}

fn load_abortable(
    process: &mut EngineProcess,
    params: &LoadParams,
    timeout: Duration,
    abort: &AtomicBool,
) -> Result<LoadedResult, EngineError> {
    let v = process.call_abortable(
        "load",
        serde_json::to_value(params).unwrap_or(Value::Null),
        &[],
        timeout,
        abort,
        |_| {},
    )?;
    serde_json::from_value(v).map_err(|e| EngineError::Transport(format!("load response: {e}")))
}

fn run_probe_pass(
    program: &str,
    process: &mut EngineProcess,
    expected: Backend,
    abort: &AtomicBool,
) -> Result<(), EngineError> {
    let value = if program == LLM_BINARY {
        let params = GenerateParams {
            prompt_profile: PromptProfile::Raw,
            system: None,
            user: LLM_PROBE_PROMPT.into(),
            max_tokens: LLM_PROBE_MAX_TOKENS,
            temperature: 0.0,
            stop: Vec::new(),
        };
        process.call_abortable(
            "generate",
            serde_json::to_value(&params).unwrap_or(Value::Null),
            &[],
            PROBE_PASS_TIMEOUT,
            abort,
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
        process.call_abortable(
            "recognize",
            serde_json::to_value(&params).unwrap_or(Value::Null),
            &[&pcm],
            PROBE_PASS_TIMEOUT,
            abort,
            |_| {},
        )?
    };
    verify_pass_backend(&value, expected)
}

fn verify_pass_backend(value: &Value, expected: Backend) -> Result<(), EngineError> {
    let actual: Backend = serde_json::from_value(value["backend"].clone())
        .map_err(|e| EngineError::Transport(format!("probe response missing backend ({e})")))?;
    if actual != expected {
        return Err(EngineError::Transport(format!(
            "probe expected backend {expected:?} but engine ran on {actual:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_devices_distinguishes_legacy_bad_request_from_transient_errors() {
        let valid = decode_devices_result(Ok(json!({
            "devices": [{"kind": "integrated", "name": "AMD Radeon 610M", "memory_total": 512}]
        })));
        assert_eq!(
            valid.as_deref().and_then(integrated_only_device).as_deref(),
            Some("AMD Radeon 610M")
        );

        let legacy = decode_devices_result(Err(EngineError::Engine {
            code: "bad_request".into(),
            message: "unknown request \"devices\"".into(),
        }));
        assert_eq!(legacy, Some(Vec::new()));

        let transport = decode_devices_result(Err(EngineError::Transport("timed out".into())));
        assert!(transport.is_none());

        let internal = decode_devices_result(Err(EngineError::Engine {
            code: "internal".into(),
            message: "transient".into(),
        }));
        assert!(internal.is_none());

        let empty_ok = decode_devices_result(Ok(json!({"devices": []})));
        assert_eq!(empty_ok, Some(Vec::new()));

        let missing_field = decode_devices_result(Ok(json!({})));
        assert!(missing_field.is_none());

        let malformed = decode_devices_result(Ok(json!({"unexpected": true})));
        assert!(malformed.is_none());
    }
}
