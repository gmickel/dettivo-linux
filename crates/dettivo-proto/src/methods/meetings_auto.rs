//! Linux additions for automatic call detection and lifecycle:
//! `meetings.dismiss` and `meetings.auto.status` (`docs/api/linux-deltas.md`).

use serde::{Deserialize, Serialize};

/// `meetings.disclosure.get` and `meetings.disclosure.acknowledge` result
/// (Linux additions): the recording disclosure and whether it was
/// acknowledged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisclosureResult {
    /// True once the acknowledgement is recorded in the state file.
    pub acknowledged: bool,
    /// ISO 8601 time of the acknowledgement, when any.
    pub acknowledged_at: Option<String>,
    /// The disclosure text the user acknowledges (the macOS message).
    pub message: String,
}

/// `meetings.dismiss` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DismissParams {
    /// The active offer id emitted on `meeting.call_detected`.
    pub offer_id: String,
}

/// `meetings.dismiss` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DismissResult {
    /// The offer id that was requested.
    pub offer_id: String,
    /// True when the offer was active and snoozed; false when no matching offer was open.
    pub dismissed: bool,
}

/// Snapshot of an open call offer awaiting Record or Dismiss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveCallOffer {
    /// Correlation id for `meetings.dismiss`.
    pub offer_id: String,
    /// Human-facing application or web meeting service name.
    pub app_name: String,
    /// Suggested meeting title.
    pub inferred_title: String,
    /// Matched browser host when detected inside a web browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_host: Option<String>,
    /// True when `auto` mode downgraded to an offer pending disclosure.
    #[serde(default)]
    pub downgraded_from_auto: bool,
}

/// `meetings.auto.status` result (and embedded on `meetings.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoDetectStatus {
    /// True while the background PipeWire call watcher is active.
    pub active: bool,
    /// Configured `[meetings.auto] mode` (`off`, `offer`, `auto`).
    pub mode: String,
    /// Effective mode after applying the disclosure gate (`auto` downgrades to `offer` until acknowledged).
    pub effective_mode: String,
    /// Whether the one-time meeting disclosure has been acknowledged.
    pub disclosure_acknowledged: bool,
    /// Configured `[meetings.auto] end_grace_seconds`.
    pub end_grace_seconds: u64,
    /// Currently open call offer, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_offer: Option<ActiveCallOffer>,
}
