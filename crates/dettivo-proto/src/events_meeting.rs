//! Linux addition event payloads for automatic call detection and lifecycle
//! (`meeting.call_detected` and `meeting.call_ended`, registered in
//! `docs/api/linux-deltas.md`).

use crate::id::Id;
use serde::{Deserialize, Serialize};

/// `engine.state` (Linux addition): an engine process transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineStatePayload {
    /// The engine binary.
    pub binary: String,
    /// `spawned`, `loaded`, `unloaded`, `crashed`, `degraded`.
    pub state: String,
    /// The model, when loaded.
    pub model: Option<String>,
    /// The backend, when loaded.
    pub backend: Option<String>,
    /// The reason, when any.
    pub reason: Option<String>,
}

/// `meeting.call_detected` (Linux addition): an external call application is
/// sustaining microphone capture and Dettivo is offering to record it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeetingCallDetectedPayload {
    /// Correlation id for `meetings.dismiss`.
    pub offer_id: String,
    /// Human-facing application or web meeting service name (`Zoom`, `Google Meet`).
    pub app_name: String,
    /// Suggested title for the meeting (`Zoom call`, `Google Meet call`).
    pub inferred_title: String,
    /// Matched browser host when the call is running inside a browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_host: Option<String>,
    /// True when `[meetings.auto] mode = "auto"` downgraded to an offer because
    /// the meeting disclosure has not been acknowledged yet.
    #[serde(default)]
    pub downgraded_from_auto: bool,
}

/// `meeting.call_ended` (Linux addition): a detected call left the microphone
/// for `end_grace_seconds` and any auto-tracked meeting was stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeetingCallEndedPayload {
    /// Meeting id stopped automatically, when a tracked meeting was recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting_id: Option<Id>,
    /// Offer id when an open offer expired (`reason = "offer_expired"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_id: Option<String>,
    /// Display name of the call app that left the microphone.
    pub app_name: String,
    /// Why the event fired (`call_left_microphone`, `offer_expired`).
    pub reason: String,
}
