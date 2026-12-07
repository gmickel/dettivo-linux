//! A dictation while a meeting records (ADR 0106). The start is admitted
//! beside the meeting when the two run on separate engine processes, and
//! the meeting is told the take's span: from 450 ms before the press
//! (the pre-roll a take may reach back to) until the take's capture
//! stopped, so under `[meetings] dictation_overlap = "exclude"` the
//! meeting's microphone track is silence there. When the meeting already
//! transcribes on the engine the dictation would use, the start is
//! refused and the pill says why.

use std::time::Instant;

use dettivo_meeting::overlap::DictationLink;
use dettivo_proto::error::{AppCode, ErrorDetails, JsonRpcError};
use dettivo_proto::events::{DictationStatePayload, Topic};
use dettivo_session::ready::PRE_ROLL;
use dettivo_session::{State, StateChange, TAP};
use serde_json::json;

use crate::daemon::Daemon;
use crate::events::EventBus;

/// The job id of the refusal's `dictation.state` pair; no session ran.
pub const REFUSED_JOB: &str = "job_dictation_refused";

/// The refusal's reason on the pill; the OSD titles a reason that starts
/// with "the meeting".
pub fn refusal_reason(provider: &str) -> String {
    format!("the meeting is transcribing on the {provider} engine")
}

/// Admits a dictation start while a meeting is active, after the
/// dictation slot was found free; answers whether the meeting marked a
/// span the caller must discard when the start fails.
pub fn admit(daemon: &Daemon, pressed_at: Instant) -> Result<bool, JsonRpcError> {
    let Some(meeting) = daemon.meetings().snapshot() else {
        return Ok(false);
    };
    let provider = daemon.engines().engine().provider().to_string();
    if provider == meeting.provider {
        return Err(refuse(daemon.bus(), &provider));
    }
    let from = pressed_at.checked_sub(PRE_ROLL).unwrap_or(pressed_at);
    Ok(daemon.meetings().dictation_link().began(from))
}

/// The `sessionActive` refusal of a dictation that would share the
/// meeting's engine process, after the pill was told why: a `failed`
/// transition and the `idle` after it, as a failed take publishes them.
fn refuse(bus: &EventBus, provider: &str) -> JsonRpcError {
    let reason = refusal_reason(provider);
    tracing::info!(provider, "dictation refused: the meeting uses its engine");
    for (state, previous) in [("failed", "idle"), ("idle", "failed")] {
        bus.publish(
            Topic::DictationState,
            json!(DictationStatePayload {
                job_id: REFUSED_JOB.into(),
                state: state.into(),
                previous_state: previous.into(),
                reason: Some(reason.clone()),
                insertion: None,
                first_words: None,
                timings: None,
                mode: None,
                notice: None,
                policy_hash: None,
            }),
        );
    }
    JsonRpcError::new(
        AppCode::Conflict,
        format!(
            "A meeting is recording on the {provider} engine the dictation would use; dictate during meetings with a model of another provider"
        ),
        ErrorDetails::conflict_kind("sessionActive"),
    )
}

/// What a dictation transition does to its span in the meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanEdge {
    /// The capture stopped: the span ends now.
    Ended,
    /// A tap: the span is forgotten.
    Discarded,
}

/// The span edge of a transition: any exit from `recording`.
pub fn span_edge(change: &StateChange) -> Option<SpanEdge> {
    if change.previous != State::Recording || change.state == State::Recording {
        return None;
    }
    Some(if change.reason.as_deref() == Some(TAP) {
        SpanEdge::Discarded
    } else {
        SpanEdge::Ended
    })
}

/// Applies a dictation transition to the meeting's span.
pub fn on_state(link: &DictationLink, change: &StateChange) {
    match span_edge(change) {
        Some(SpanEdge::Ended) => link.ended(Instant::now()),
        Some(SpanEdge::Discarded) => link.discarded(),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(state: State, previous: State, reason: Option<&str>) -> StateChange {
        StateChange {
            job_id: "job".into(),
            state,
            previous,
            reason: reason.map(str::to_string),
            insertion: None,
            first_words: None,
            timings: None,
            mode: None,
            notice: None,
            policy_hash: None,
        }
    }

    #[test]
    fn a_span_ends_when_capture_stops_and_a_tap_leaves_none() {
        use State::*;
        assert_eq!(span_edge(&change(Recording, Idle, None)), None);
        assert_eq!(
            span_edge(&change(Recording, Recording, Some("locked"))),
            None,
            "a lock keeps recording"
        );
        assert_eq!(
            span_edge(&change(Transcribing, Recording, None)),
            Some(SpanEdge::Ended)
        );
        assert_eq!(
            span_edge(&change(Cancelled, Recording, Some(TAP))),
            Some(SpanEdge::Discarded)
        );
        assert_eq!(
            span_edge(&change(Cancelled, Recording, Some("cancelled"))),
            Some(SpanEdge::Ended)
        );
        assert_eq!(
            span_edge(&change(Failed, Recording, Some("device lost: x"))),
            Some(SpanEdge::Ended)
        );
        assert_eq!(span_edge(&change(Idle, Inserting, None)), None);
    }

    #[test]
    fn the_refusal_reason_names_the_engine_for_the_pill() {
        let reason = refusal_reason("whisper");
        assert!(reason.starts_with("the meeting"), "{reason}");
        assert!(reason.contains("whisper"));
    }
}
