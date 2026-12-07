//! `dictation.start`, `stop`, `cancel`, `status` and the Linux addition
//! `reinsert_last`.

use std::time::{Duration, Instant};

use dettivo_proto::error::{AppCode, ErrorDetails, JsonRpcError};
use dettivo_proto::id::Id;
use dettivo_proto::methods::dictation::{
    CancelParams, CancelResult, DictationMode, EdgeParams, PauseResult, ReinsertLastResult,
    SessionTarget as WireTarget, StartParams, StartResult, StatusResult, StopParams, StopResult,
};
use dettivo_proto::runtime::{JobState, JobStatus, RefKind, TranscriptRef};
use dettivo_session::machine::Snapshot;
use dettivo_session::{SessionTarget, State};
use serde_json::Value;

use super::{json, params};
use crate::actions;

use crate::daemon::Daemon;

/// The oldest edge time a caller may report: anything older is a clock
/// from another time namespace or a stale value, and the arrival counts.
const MAX_EDGE_AGE: Duration = Duration::from_secs(2);

/// When a press, release or toggle happened: the time the CLI saw it
/// (`at_ns`, ADR 0093) when it gave one, else when the call arrived.
pub fn edge_time(value: Value) -> Result<Instant, JsonRpcError> {
    let (arrived, now_ns) = (
        Instant::now(),
        dettivo_proto::methods::dictation::monotonic_ns(),
    );
    let p: EdgeParams = params(value)?;
    Ok(edge_instant(arrived, now_ns, p.at_ns))
}

fn edge_instant(arrived: Instant, now_ns: u64, at_ns: Option<u64>) -> Instant {
    at_ns
        .and_then(|at| now_ns.checked_sub(at))
        .map(Duration::from_nanos)
        .filter(|age| *age <= MAX_EDGE_AGE)
        .and_then(|age| arrived.checked_sub(age))
        .unwrap_or(arrived)
}

/// The guards a caller captured itself, as a session target. A pid that
/// is not a number is `INVALID_PARAMS` naming the field.
fn expected_target(p: &StartParams) -> Result<Option<SessionTarget>, JsonRpcError> {
    let pid = match p.expected_target_pid.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(text) => Some(text.parse::<u32>().map_err(|_| {
            JsonRpcError::new(
                AppCode::InvalidParams,
                "expected_target_pid must be a process id",
                ErrorDetails::empty(),
            )
        })?),
    };
    let app_id = p
        .expected_target_bundle_id
        .clone()
        .filter(|s| !s.trim().is_empty());
    let target = SessionTarget {
        app_id,
        pid,
        window: None,
        browser_host: None,
        unverified: false,
    };
    Ok((!target.is_empty()).then_some(target))
}

fn wire_target(t: &SessionTarget) -> WireTarget {
    WireTarget {
        app_id: t.app_id.clone(),
        pid: t.pid,
    }
}

/// The contract job for a snapshot.
pub fn job(snapshot: &Snapshot) -> JobStatus {
    let (state, message) = match snapshot.state {
        State::Recording => (JobState::Running, Some("listening".to_string())),
        State::Transcribing => (JobState::Running, Some("transcribing".to_string())),
        State::Inserting => (JobState::Running, Some("inserting".to_string())),
        State::Idle => (JobState::Succeeded, None),
        State::Cancelled => (JobState::Cancelled, None),
        State::Failed => (JobState::Failed, None),
    };
    JobStatus {
        job_id: snapshot.job_id.clone(),
        state,
        progress: snapshot.progress,
        message: message.map(|m| {
            format!(
                "{m} with {}/{}",
                snapshot.policy.provider, snapshot.policy.model
            )
        }),
        error: snapshot.error.clone(),
    }
}

/// `dictation.start` for the call that arrived `at`.
pub fn start(daemon: &Daemon, params_value: Value, at: Instant) -> Result<Value, JsonRpcError> {
    let p: StartParams = params(params_value)?;
    // A field left out means the configured value, as the hotkey path
    // has it, so a client never has to guess what the file says.
    let mode = p.mode.map(DictationMode::as_str);
    let language = p.language.trim();
    let language = (!language.is_empty()).then_some(language);
    let expected = expected_target(&p)?;
    let snapshot = actions::start(daemon, language, mode, expected, at)?;
    json(StartResult {
        job: job(&snapshot),
    })
}

/// `dictation.toggle`: the daemon serializes the decision with capture starts.
pub fn toggle(daemon: &Daemon, at: Instant) -> Result<Value, JsonRpcError> {
    match actions::toggle(daemon, at)? {
        actions::Toggle::Started(snapshot) => json(StartResult {
            job: job(&snapshot),
        }),
        actions::Toggle::Stopped(transcript) => stopped(*transcript),
    }
}

/// `dictation.press` and `dictation.release` (Linux additions, ADR 0083):
/// one edge of the hold chord through the hold key. A take the edge
/// finished is settled before the answer, as `dictation.stop` does.
pub fn hold(daemon: &Daemon, edge: crate::hold::Edge, at: Instant) -> Result<Value, JsonRpcError> {
    let outcome = daemon.hotkeys().hold().on(daemon, edge, at)?;
    if let Some(job) = &outcome.stop {
        match daemon.dictation().stop_expected(job, at) {
            Ok(_) | Err(dettivo_session::SessionError::NoSession) => {}
            Err(e) => return Err(actions::session_error(e)),
        }
    }
    json(outcome.result)
}

/// `dictation.stop` for the call that arrived `at`; with `print` the take
/// is finished without inserting and the text comes back in the result.
pub fn stop(daemon: &Daemon, params_value: Value, at: Instant) -> Result<Value, JsonRpcError> {
    let p: StopParams = params(params_value)?;
    if p.print {
        let transcript = actions::stop_print(daemon, at)?;
        let text = transcript.text.clone();
        let mut result = stop_result(transcript)?;
        result.text = Some(text);
        return json(result);
    }
    stopped(actions::stop(daemon, at)?)
}

fn stopped(transcript: dettivo_session::Transcript) -> Result<Value, JsonRpcError> {
    json(stop_result(transcript)?)
}

fn stop_result(transcript: dettivo_session::Transcript) -> Result<StopResult, JsonRpcError> {
    Ok(StopResult {
        reference: TranscriptRef {
            kind: RefKind::Dictation,
            id: Id::new(transcript.id.clone()).map_err(|e| {
                JsonRpcError::new(AppCode::InternalError, e.to_string(), ErrorDetails::empty())
            })?,
        },
        job: JobStatus {
            job_id: transcript.job_id.clone(),
            state: JobState::Succeeded,
            progress: 1.0,
            message: None,
            error: None,
        },
        insertion: transcript.insertion,
        text: None,
    })
}

/// `dictation.cancel`.
pub fn cancel(daemon: &Daemon, params_value: Value) -> Result<Value, JsonRpcError> {
    let p: CancelParams = params(params_value)?;
    let expected = p.expected_job_id.as_deref();
    // A Return the take waits to send is dropped first, so it never goes
    // while the cancel waits for the take to finish storing (ADR 0108).
    let dropped = daemon.dictation().cancel_submit(expected);
    let snapshot = match (daemon.dictation().cancel_expected(expected), dropped) {
        (Ok(snapshot), _) => snapshot,
        // With no take to cancel, the dropped Return is the answer; its text
        // stays.
        (Err(dettivo_session::SessionError::NoSession), Some(job_id)) => {
            return json(CancelResult {
                job: JobStatus {
                    job_id,
                    state: JobState::Succeeded,
                    progress: 1.0,
                    message: Some("submit cancelled".into()),
                    error: None,
                },
            });
        }
        (Err(e), _) => return Err(actions::session_error(e)),
    };
    json(CancelResult {
        job: job(&snapshot),
    })
}

/// `dictation.status`.
pub fn status(daemon: &Daemon) -> Result<Value, JsonRpcError> {
    let snapshot = daemon.dictation().snapshot();
    json(StatusResult {
        is_active: snapshot.is_some(),
        job: snapshot.as_ref().map(job),
        context_pack: None,
        // An unverified origin names no window: the field stays absent.
        target: snapshot
            .as_ref()
            .and_then(|s| s.target.as_ref())
            .filter(|t| !t.unverified)
            .map(wire_target),
        locked: snapshot
            .as_ref()
            .is_some_and(|s| daemon.hotkeys().hold().locked(&s.job_id)),
    })
}

/// `dictation.reinsert_last` (Linux addition): the session's last
/// transcript, or after a restart the newest item in the store.
pub fn reinsert_last(daemon: &Daemon) -> Result<Value, JsonRpcError> {
    let (id, insertion) = actions::reinsert_last(daemon)?;
    json(ReinsertLastResult {
        reference: TranscriptRef {
            kind: RefKind::Dictation,
            id: Id::new(id).map_err(|e| {
                JsonRpcError::new(AppCode::InternalError, e.to_string(), ErrorDetails::empty())
            })?,
        },
        insertion,
    })
}

/// `dictation.pause` and `dictation.resume` (Linux additions, ADR 0092):
/// the always-ready microphone closes before the answer, unless a take
/// still taps it, which closes it once the take stops; a resume lets it
/// reopen.
pub fn pause(daemon: &Daemon, paused: bool) -> Result<Value, JsonRpcError> {
    daemon.dictation().ready().set_paused(paused);
    crate::ready::tick(daemon);
    json(PauseResult { paused })
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    /// ADR 0093: an edge the CLI saw 300 ms before the call arrived is
    /// timed from the key; a time from the future or older than 2 s falls
    /// back to the arrival.
    #[test]
    fn an_edge_counts_from_when_the_cli_saw_it() {
        let arrived = Instant::now();
        let now = 10_000_000_000;
        let ms = |n: u64| n * 1_000_000;
        assert_eq!(
            edge_instant(arrived, now, Some(now - ms(300))),
            arrived - Duration::from_millis(300)
        );
        assert_eq!(edge_instant(arrived, now, None), arrived);
        assert_eq!(edge_instant(arrived, now, Some(now + ms(5))), arrived);
        assert_eq!(edge_instant(arrived, now, Some(now - ms(2_500))), arrived);
    }
}
