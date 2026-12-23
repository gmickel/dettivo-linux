//! Round-trip payload validators for the engine wire protocol fixtures.

use serde::Serialize;
use serde_json::Value;

use super::{
    CancelParams, DetectSpeechParams, DetectSpeechResult, DiarizeParams, DiarizeResult,
    EmbedParams, EmbedResult, Empty, ErrorEvent, FeedSpeechParams, FeedSpeechResult,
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
        "unload" | "status" => rt::<Empty>(payload),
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
