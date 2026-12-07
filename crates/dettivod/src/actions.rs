//! The dictation verbs as one path for every caller: the `dictation.*`
//! handlers, a compositor binding through the CLI, the portal and the
//! evdev backend. Every start captures the focused window before the
//! microphone opens (FR-H2), and a hotkey press while a dictation runs is
//! ignored with a log line, never a second session. A dictation may run
//! beside a meeting (`meeting_overlap`, ADR 0106).

use std::sync::Arc;
use std::time::Instant;

use dettivo_hotkeys::{Action, HotkeyEvent};
use dettivo_proto::error::{AppCode, ErrorDetails, JsonRpcError};
use dettivo_proto::runtime::InsertionResult;
use dettivo_session::machine::Snapshot;
use dettivo_session::{SessionError, SessionTarget, Transcript};

use crate::daemon::{Daemon, blocking};
use crate::hold::Edge;

/// The `CONFLICT` kind of a stop whose take the speech gate found silent.
pub const NO_SPEECH: &str = "noSpeech";

/// Maps a session refusal to the wire error.
pub fn session_error(e: SessionError) -> JsonRpcError {
    let message = e.to_string();
    match e {
        SessionError::Active => JsonRpcError::new(
            AppCode::Conflict,
            message,
            ErrorDetails::conflict_kind("sessionActive"),
        ),
        SessionError::NoSession | SessionError::NoTranscript => {
            JsonRpcError::new(AppCode::NotFound, message, ErrorDetails::empty())
        }
        SessionError::ModelMissing { .. } => {
            JsonRpcError::new(AppCode::NotFound, message, ErrorDetails::empty())
        }
        SessionError::ModeUnknown(_) => {
            JsonRpcError::new(AppCode::InvalidParams, message, ErrorDetails::empty())
        }
        SessionError::Cancelled => JsonRpcError::new(
            AppCode::Conflict,
            message,
            ErrorDetails::conflict_kind("sessionCancelled"),
        ),
        SessionError::Delivering => JsonRpcError::new(
            AppCode::Conflict,
            message,
            ErrorDetails::conflict_kind("sessionDelivering"),
        ),
        SessionError::NoSpeech => JsonRpcError::new(
            AppCode::Conflict,
            message,
            ErrorDetails::conflict_kind(NO_SPEECH),
        ),
        SessionError::Audio(_) | SessionError::Failed(_) => {
            JsonRpcError::new(AppCode::InternalError, message, ErrorDetails::empty())
        }
    }
}

/// The focused window right now, through the session's probe: the
/// session's origin, or an unverified one when the probe saw nothing.
pub fn capture_target(daemon: &Daemon) -> SessionTarget {
    let settings = daemon.insert_settings();
    let probed = blocking(|| {
        let session = daemon.insert.session();
        daemon.insert.probe_context(&session, &settings)
    });
    session_target(probed)
}

/// The session target a probe's answer becomes. A probe that failed or
/// saw no focused window is an unverified origin, never an unguarded
/// one: the take goes to the clipboard rather than to whatever window
/// has the focus once the take is transcribed.
pub fn session_target(probed: dettivo_insert::service::Probed) -> SessionTarget {
    match probed.target {
        Some(target) => {
            tracing::debug!(probe = probed.probe, "target captured at start");
            SessionTarget {
                app_id: Some(target.app_id),
                pid: target.pid,
                window: probed.window,
                browser_host: target.browser_host,
                unverified: false,
            }
        }
        None => {
            tracing::warn!(
                probe = probed.probe,
                "no focused window at start: the take will go to the clipboard"
            );
            SessionTarget::unverified()
        }
    }
}

/// Starts a session for the press that arrived at `pressed_at`.
/// `expected` is a target the caller captured itself; without one the
/// daemon probes the focused window now.
pub fn start(
    daemon: &Daemon,
    language: Option<&str>,
    mode: Option<&str>,
    expected: Option<SessionTarget>,
    pressed_at: Instant,
) -> Result<Snapshot, JsonRpcError> {
    let _reservation = daemon.capture_start_lock();
    start_reserved(daemon, language, mode, expected, pressed_at)
}

fn start_reserved(
    daemon: &Daemon,
    language: Option<&str>,
    mode: Option<&str>,
    expected: Option<SessionTarget>,
    pressed_at: Instant,
) -> Result<Snapshot, JsonRpcError> {
    let loaded = daemon.config();
    let policy = crate::dictation::Dictation::policy(
        &loaded,
        &daemon.paths,
        daemon.engines().model_path(),
        language,
        mode,
    );
    if daemon.dictation().snapshot().is_some() {
        return Err(session_error(SessionError::Active));
    }
    // A meeting marks the span before the slow steps below, so its
    // holdback still covers the pre-roll; a start that fails forgets it.
    // One engine for the admission and the take, so a selection changed
    // meanwhile never starts the take on the meeting's engine.
    let min_hold = policy.min_hold;
    let engine = daemon.engines().engine();
    let marked = crate::meeting_overlap::admit(daemon, engine.provider(), pressed_at)?;
    let started = start_admitted(daemon, &loaded, policy, engine, expected, pressed_at);
    if marked {
        if started.is_ok() {
            daemon
                .meetings()
                .dictation_link()
                .committed(pressed_at + min_hold);
        } else {
            daemon.meetings().dictation_link().discarded();
        }
    }
    started
}

fn start_admitted(
    daemon: &Daemon,
    loaded: &dettivo_core::config::Loaded,
    policy: dettivo_session::Policy,
    engine: Arc<dyn dettivo_speech::SttEngine>,
    expected: Option<SessionTarget>,
    pressed_at: Instant,
) -> Result<Snapshot, JsonRpcError> {
    let target = match expected {
        Some(t) if !t.is_empty() => t,
        _ => capture_target(daemon),
    };
    daemon.engines().ensure_selected_verified()?;
    let vad = daemon.engines().voice_detector(&daemon.paths, loaded);
    daemon.engines().preload_session_start();
    daemon
        .dictation()
        .start(policy, engine, vad, daemon, Some(target), pressed_at)
        .map_err(session_error)
}

/// Resolves a toggle that arrived `at` under the capture reservation, then
/// settles that take. Toggles during settlement join the same job rather
/// than start another recording.
pub fn toggle(daemon: &Daemon, at: Instant) -> Result<Toggle, JsonRpcError> {
    match toggle_decision(daemon, at)? {
        ToggleDecision::Started(snapshot) => Ok(Toggle::Started(snapshot)),
        ToggleDecision::Stop(id) => daemon
            .dictation()
            .stop_expected(&id, at)
            .map(|t| Toggle::Stopped(Box::new(t)))
            .map_err(session_error),
    }
}

fn toggle_decision(daemon: &Daemon, at: Instant) -> Result<ToggleDecision, JsonRpcError> {
    let _reservation = daemon.capture_start_lock();
    match daemon.dictation().snapshot() {
        Some(snapshot) => Ok(ToggleDecision::Stop(snapshot.job_id)),
        // A toggled take is hands-free: its stop phrase ends it (ADR 0108).
        None => start_reserved(daemon, None, None, None, at).map(|s| {
            daemon.dictation().set_hands_free(&s.job_id);
            ToggleDecision::Started(Box::new(s))
        }),
    }
}

enum ToggleDecision {
    Started(Box<Snapshot>),
    Stop(String),
}

/// The result of the daemon-owned toggle decision.
pub enum Toggle {
    /// A newly recording take.
    Started(Box<Snapshot>),
    /// A settled take.
    Stopped(Box<Transcript>),
}

/// Stops and finishes the session for a release that arrived `at`.
pub fn stop(daemon: &Daemon, at: Instant) -> Result<Transcript, JsonRpcError> {
    daemon.dictation().stop(at).map_err(session_error)
}

/// Stops and finishes the session without inserting the text, for the
/// call that arrived `at`.
pub fn stop_print(daemon: &Daemon, at: Instant) -> Result<Transcript, JsonRpcError> {
    daemon.dictation().stop_print(at).map_err(session_error)
}

/// Cancels the session.
pub fn cancel(daemon: &Daemon) -> Result<Snapshot, JsonRpcError> {
    daemon.dictation().cancel().map_err(session_error)
}

/// Inserts the last transcript again: the session's last transcript, or
/// after a restart the newest item in the store. The item id and the
/// insertion result come back.
pub fn reinsert_last(daemon: &Daemon) -> Result<(String, InsertionResult), JsonRpcError> {
    match daemon.dictation().reinsert_last() {
        Ok(t) => {
            let insertion = t
                .insertion
                .unwrap_or_else(|| daemon.dictation().inserter().insert(&t.text, None));
            Ok((t.id, insertion))
        }
        Err(SessionError::NoTranscript) => {
            let item = daemon
                .history()
                .with_store(|store| store.latest())
                .map_err(crate::history::store_error)?
                .ok_or_else(|| session_error(SessionError::NoTranscript))?;
            let insertion = daemon.dictation().inserter().insert(&item.final_text, None);
            Ok((item.id, insertion))
        }
        Err(e) => Err(session_error(e)),
    }
}

/// What a hotkey does. Runs on the one action worker, in order; a stop
/// waits for the transcription and the insertion on a thread of its own,
/// so a cancel pressed meanwhile is acted on at once instead of queueing
/// behind the text it was meant to stop.
pub fn on_hotkey(daemon: &Arc<Daemon>, event: HotkeyEvent, at: Instant) {
    daemon.hotkeys().note_press();
    let action = match event {
        HotkeyEvent::Press(a) | HotkeyEvent::Release(a) => a.id(),
    };
    let outcome: Result<&str, JsonRpcError> = match event {
        HotkeyEvent::Press(Action::PushToTalk) => hold(daemon, Edge::Press, at),
        HotkeyEvent::Release(Action::PushToTalk) => hold(daemon, Edge::Release, at),
        HotkeyEvent::Press(Action::Toggle) => return toggle_detached(daemon, action, at),
        // The chord drops a Return still waiting first, then the take.
        HotkeyEvent::Press(Action::Cancel) => {
            let dropped = daemon.dictation().cancel_submit(None).is_some();
            match cancel(daemon) {
                Err(_) if dropped => Ok("submit cancelled"),
                other => other.map(|_| "cancelled"),
            }
        }
        HotkeyEvent::Press(Action::ReinsertLast) => reinsert_last(daemon).map(|_| "reinserted"),
        HotkeyEvent::Release(_) => return,
    };
    report(action, outcome);
}

fn toggle_detached(daemon: &Arc<Daemon>, action: &'static str, at: Instant) {
    match toggle_decision(daemon, at) {
        Ok(ToggleDecision::Started(_)) => report(action, Ok("started")),
        Ok(ToggleDecision::Stop(id)) => stop_job_detached(daemon, action, id, at),
        Err(error) => report(action, Err(error)),
    }
}

/// The hold key's answer to an edge, as the line `report` logs. A press
/// while another session runs is ignored, never a second session.
fn hold(daemon: &Arc<Daemon>, edge: Edge, at: Instant) -> Result<&'static str, JsonRpcError> {
    match daemon.hotkeys().hold().on(&**daemon, edge, at) {
        Ok(outcome) => Ok(match outcome.result.action.as_str() {
            "started" => "started",
            "stopped" => {
                if let Some(job) = outcome.stop {
                    stop_job_detached(daemon, "push_to_talk", job, at);
                }
                "stopping"
            }
            "locked" => "locked",
            "discarded" => "discarded",
            _ => "nothing",
        }),
        Err(e) if e.app_code() == AppCode::Conflict => {
            tracing::info!(
                action = "push_to_talk",
                "hotkey press ignored: a session is active"
            );
            Ok("nothing")
        }
        Err(e) => Err(e),
    }
}

/// Settles the named take, released `at`, on a thread of its own; the
/// outcome is logged.
fn stop_job_detached(daemon: &Arc<Daemon>, action: &'static str, job_id: String, at: Instant) {
    let owned = daemon.clone();
    let job = job_id.clone();
    let spawned = std::thread::Builder::new()
        .name("hotkey-stop".into())
        .spawn(move || {
            report(
                action,
                owned
                    .dictation()
                    .stop_expected(&job, at)
                    .map(|_| "stopped")
                    .map_err(session_error),
            )
        });
    if let Err(e) = spawned {
        tracing::warn!(action, error = %e, "hotkey stop thread not started; stopping inline");
        report(
            action,
            daemon
                .dictation()
                .stop_expected(&job_id, at)
                .map(|_| "stopped")
                .map_err(session_error),
        );
    }
}

/// Logs what a hotkey did, or why it was refused.
fn report(action: &'static str, outcome: Result<&str, JsonRpcError>) {
    match outcome {
        Ok(what) => tracing::info!(action, what, "hotkey"),
        Err(e) if e.app_code() == AppCode::NotFound => {
            tracing::debug!(
                action,
                code = e.app_code().as_str(),
                "hotkey without a session"
            )
        }
        Err(e) => tracing::warn!(
            action,
            code = e.app_code().as_str(),
            "hotkey action refused"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dettivo_insert::service::Probed;
    use dettivo_proto::methods::insert::Target;

    /// A probe that saw the window keeps its identity; one that saw
    /// nothing is an unverified origin, never an unguarded one.
    #[test]
    fn a_failed_probe_at_start_is_an_unverified_origin_not_an_unguarded_one() {
        let seen = session_target(Probed {
            probe: "hyprland",
            target: Some(Target {
                app_id: "foot".into(),
                pid: Some(42),
                title_hash: "h".into(),
                is_dettivo: false,
                xwayland: false,
                browser_host: None,
                browser_url: None,
                resolved_preset: None,
            }),
            window: Some("0x1".into()),
        });
        assert_eq!(
            seen,
            SessionTarget {
                app_id: Some("foot".into()),
                pid: Some(42),
                window: Some("0x1".into()),
                browser_host: None,
                unverified: false,
            }
        );
        let unseen = session_target(Probed {
            probe: "hyprland",
            target: None,
            window: None,
        });
        assert!(unseen.unverified && unseen.is_empty());
        assert_ne!(unseen, SessionTarget::default(), "distinct from no guard");
    }
}
