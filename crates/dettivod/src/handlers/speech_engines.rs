//! `speech.engines` and shared engine backend/device formatting helpers
//! used by both `speech.engines` and `llm.engine.status`.

use dettivo_engine_proto::{Backend, BackendPreference, DeviceKind};
use dettivo_proto::error::JsonRpcError;
use dettivo_proto::methods::speech::{EngineBackend, EngineStatus, EnginesResult};
use serde_json::Value;

use super::json;
use crate::daemon::Daemon;

pub(super) fn device_kind_str(kind: DeviceKind) -> String {
    match kind {
        DeviceKind::Discrete => "discrete".into(),
        DeviceKind::Integrated => "integrated".into(),
        DeviceKind::Cpu => "cpu".into(),
    }
}

pub(super) fn preference_str(pref: BackendPreference) -> String {
    match pref {
        BackendPreference::Auto => "auto".into(),
        BackendPreference::Vulkan => "vulkan".into(),
        BackendPreference::Cuda => "cuda".into(),
        BackendPreference::Cpu => "cpu".into(),
    }
}

pub(super) fn integrated_hint(
    binary: &str,
    preference: Option<BackendPreference>,
    backend: Option<Backend>,
    device_kind: Option<DeviceKind>,
    reason: Option<&str>,
) -> Option<String> {
    if preference != Some(BackendPreference::Auto)
        || backend != Some(Backend::Vulkan)
        || device_kind != Some(DeviceKind::Integrated)
        || reason.is_some_and(|r| r.contains("auto probe"))
    {
        return None;
    }
    let section = match binary {
        "dettivo-engine-parakeet" => "parakeet",
        "dettivo-engine-llm" => "llm",
        "dettivo-engine-nemotron" | "dettivo-engine-diarize" => "diarize",
        _ => "whisper",
    };
    Some(format!(
        "integrated GPU under auto; set [engines.{section}] backend = \"cpu\" if CPU is faster"
    ))
}

/// `speech.engines`.
pub fn engines(daemon: &Daemon) -> Result<Value, JsonRpcError> {
    let engines = daemon
        .engines()
        .status()
        .into_iter()
        .map(|s| {
            let backend_hint = integrated_hint(
                &s.binary,
                s.preference,
                s.backend,
                s.device_kind,
                s.reason.as_deref(),
            );
            EngineStatus {
                binary: s.binary,
                directory: s
                    .path
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .map(|d| d.to_string_lossy().into_owned()),
                path: s.path.map(|p| p.to_string_lossy().into_owned()),
                running: s.running,
                model: s.model,
                backend: s.backend.map(|b| match b {
                    Backend::Vulkan => EngineBackend::Vulkan,
                    Backend::Cuda => EngineBackend::Cuda,
                    Backend::Cpu => EngineBackend::Cpu,
                }),
                reason: s.reason,
                device_kind: s.device_kind.map(device_kind_str),
                device_name: s.device_name,
                backend_preference: s.preference.map(preference_str),
                backend_hint,
                crashes: s.crashes,
                degraded: s.degraded,
                warm: s.warm,
                memory_bytes: s.memory_bytes,
            }
        })
        .collect();
    let probe_cache_path = Some(
        daemon
            .paths
            .cache_dir
            .join(dettivo_speech::probe_cache::CACHE_FILE)
            .to_string_lossy()
            .into_owned(),
    );
    json(EnginesResult {
        engines,
        probe_cache_path,
    })
}
