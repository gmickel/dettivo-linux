//! Off-slot probe execution, staging, and device-inventory helpers for
//! `supervisor_probe`.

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
pub(super) struct TempProcess(Option<EngineProcess>);

impl TempProcess {
    pub(super) fn new(p: EngineProcess) -> Self {
        Self(Some(p))
    }

    pub(super) fn as_mut(&mut self) -> &mut EngineProcess {
        self.0.as_mut().expect("temp process still owned")
    }

    pub(super) fn into_inner(mut self) -> EngineProcess {
        self.0.take().expect("temp process still owned")
    }
}

impl Drop for TempProcess {
    fn drop(&mut self) {
        if let Some(mut proc) = self.0.take() {
            let _ = proc.call("unload", json!({}), &[], Duration::from_secs(1), |_| {});
            proc.terminate();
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
    Failed,
}

impl Supervisor {
    pub(super) fn measure_ephemeral(
        &self,
        job: &ProbeJob,
        load_timeout: Duration,
        cancel: &AtomicBool,
    ) -> MeasureOutcome {
        if cancel.load(Ordering::SeqCst) {
            return MeasureOutcome::Failed;
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        let mut proc = match EngineProcess::spawn(&job.binary_path, false) {
            Ok(p) => TempProcess::new(p),
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe spawn failed");
                return MeasureOutcome::Failed;
            }
        };
        let inv = query_devices(proc.as_mut());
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
            Err(EngineError::Cancelled) => return MeasureOutcome::Failed,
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
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        // Pass 1: unmeasured Vulkan warm-up at the exact probe shape.
        if let Err(e) = run_probe_pass(&job.program, proc.as_mut(), Backend::Vulkan, cancel) {
            tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan warm-up failed; keeping CPU");
            return MeasureOutcome::Failed;
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        // Pass 2: timed steady-state Vulkan pass.
        let t_vk = Instant::now();
        if let Err(e) = run_probe_pass(&job.program, proc.as_mut(), Backend::Vulkan, cancel) {
            tracing::warn!(engine = %job.binary, error = %e, "probe Vulkan pass failed; keeping CPU");
            return MeasureOutcome::Failed;
        }
        let vulkan_ms = t_vk.elapsed().as_secs_f64() * 1000.0;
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
            Err(e) => {
                tracing::warn!(engine = %job.binary, error = %e, "probe CPU load failed");
                return MeasureOutcome::Failed;
            }
        }
        if self.waiting(&job.binary) {
            return MeasureOutcome::Yielded;
        }
        let t_cpu = Instant::now();
        if let Err(e) = run_probe_pass(&job.program, proc.as_mut(), Backend::Cpu, cancel) {
            tracing::warn!(engine = %job.binary, error = %e, "probe CPU pass failed");
            return MeasureOutcome::Failed;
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
    ) -> Result<Option<LoadedResult>, String> {
        if self.waiting(&job.binary) {
            return Ok(None);
        }
        let loaded = load_abortable(proc.as_mut(), &job.orig_params, load_timeout, cancel)
            .map_err(|e| format!("staging Vulkan load failed: {e}"))?;
        if loaded.backend != Backend::Vulkan
            || loaded.device_kind != Some(DeviceKind::Integrated)
            || loaded.device_name.as_deref() != Some(job.device_name.as_str())
        {
            return Err(format!(
                "staging load landed on {:?}/{:?} instead of integrated Vulkan ({})",
                loaded.backend, loaded.device_name, job.device_name
            ));
        }
        if job.program != LLM_BINARY {
            if self.waiting(&job.binary) {
                return Ok(None);
            }
            let silence = vec![0i16; warm_up::samples(&job.program)];
            let pcm = dettivo_engine_proto::pcm_to_bytes(&silence);
            let params = RecognizeParams {
                language: "en".into(),
                prompt: None,
                timestamps: false,
                vocabulary: None,
            };
            let v = proc
                .as_mut()
                .call_abortable(
                    "recognize",
                    serde_json::to_value(&params).unwrap_or(Value::Null),
                    &[&pcm],
                    Duration::from_secs(90),
                    cancel,
                    |_| {},
                )
                .map_err(|e| format!("staging warm-up failed: {e}"))?;
            verify_pass_backend(&v, Backend::Vulkan)
                .map_err(|e| format!("staging warm-up fell back: {e}"))?;
        }
        Ok(Some(loaded))
    }
}

pub(super) fn query_devices(process: &mut EngineProcess) -> Vec<DeviceInfo> {
    match process.call("devices", json!({}), &[], DEVICES_TIMEOUT, |_| {}) {
        Ok(v) => serde_json::from_value::<DevicesResult>(v)
            .map(|r| r.devices)
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    }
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
