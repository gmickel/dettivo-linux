//! Round-trip payload validators for the engine wire protocol fixtures.

use serde::Serialize;
use serde_json::Value;

use super::{
    CancelParams, DetectSpeechParams, DetectSpeechResult, DevicesResult, DiarizeParams,
    DiarizeResult, EmbedParams, EmbedResult, Empty, ErrorEvent, FeedSpeechParams, FeedSpeechResult,
    GenerateParams, GenerateResult, LoadParams, LoadedResult, PartialEvent, ProgressEvent,
    RecognizeParams, RecognizeResult, StatusResult, TagParams, TagResult,
};

fn rt<T: serde::de::DeserializeOwned + Serialize>(v: &Value) -> Result<Value, String> {
    let typed: T = serde_path_to_error::deserialize(v.clone()).map_err(|e| e.to_string())?;
    serde_json::to_value(typed).map_err(|e| e.to_string())
}

/// Round-trips a request payload through its type, naming the field on drift.
pub fn check_request(name: &str, payload: &Value) -> Result<Value, String> {
    match name {
        "load" => rt::<LoadParams>(payload),
        "unload" | "status" | "devices" => rt::<Empty>(payload),
        "recognize" => rt::<RecognizeParams>(payload),
        "detect_speech" => rt::<DetectSpeechParams>(payload),
        "feed_speech" => rt::<FeedSpeechParams>(payload),
        "generate" => rt::<GenerateParams>(payload),
        "diarize" => rt::<DiarizeParams>(payload),
        "embed" => rt::<EmbedParams>(payload),
        "tag" => rt::<TagParams>(payload),
        "cancel" => rt::<CancelParams>(payload),
        other => Err(format!("unknown request {other:?}")),
    }
}

/// Round-trips a response payload through its type.
pub fn check_response(name: &str, payload: &Value) -> Result<Value, String> {
    match name {
        "load" => rt::<LoadedResult>(payload),
        "unload" | "cancel" => rt::<Empty>(payload),
        "recognize" => rt::<RecognizeResult>(payload),
        "detect_speech" => rt::<DetectSpeechResult>(payload),
        "feed_speech" => rt::<FeedSpeechResult>(payload),
        "generate" => rt::<GenerateResult>(payload),
        "diarize" => rt::<DiarizeResult>(payload),
        "embed" => rt::<EmbedResult>(payload),
        "tag" => rt::<TagResult>(payload),
        "status" => rt::<StatusResult>(payload),
        "devices" => rt::<DevicesResult>(payload),
        "error" => rt::<ErrorEvent>(payload),
        other => Err(format!("unknown response {other:?}")),
    }
}

/// Round-trips an event payload through its type.
pub fn check_event(name: &str, payload: &Value) -> Result<Value, String> {
    match name {
        "progress" => rt::<ProgressEvent>(payload),
        "partial" => rt::<PartialEvent>(payload),
        "loaded" => rt::<LoadedResult>(payload),
        "error" => rt::<ErrorEvent>(payload),
        other => Err(format!("unknown event {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::DeviceKind;
    use crate::messages::Backend;

    /// Legacy `LoadedResult` schema before `device_kind` / `device_name` existed,
    /// with `deny_unknown_fields` matching an older `dettivod` during upgrade.
    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LegacyLoadedResult {
        #[allow(dead_code)]
        model: String,
        #[allow(dead_code)]
        backend: Backend,
        #[allow(dead_code)]
        reason: String,
        #[allow(dead_code)]
        #[serde(default)]
        fallback_reason: Option<String>,
    }

    #[test]
    fn default_wire_loaded_result_decodes_on_old_strict_daemon() {
        // Without DETTIVO_ENGINE_DEVICE_METADATA=1, `for_wire()` must omit
        // `device_kind` and `device_name` so a pre-restart daemon accepts it.
        if crate::backend::client_supports_device_metadata() {
            return;
        }
        let wire = LoadedResult {
            model: "/m.gguf".into(),
            backend: Backend::Vulkan,
            reason: "ok".into(),
            fallback_reason: None,
            device_kind: Some(DeviceKind::Integrated),
            device_name: Some("Radeon 610M".into()),
        }
        .for_wire();
        let encoded = serde_json::to_value(&wire).unwrap();
        assert!(encoded.get("device_kind").is_none());
        assert!(encoded.get("device_name").is_none());
        let decoded: LegacyLoadedResult = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.backend, Backend::Vulkan);
    }
}
