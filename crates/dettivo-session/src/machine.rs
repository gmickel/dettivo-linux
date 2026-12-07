//! The state machine: `idle → recording → transcribing → inserting → idle`
//! with `cancelled` and `failed` exits. One session per daemon; the active
//! flag is reserved synchronously in `start` before anything else runs
//! (Appendix D), so a second `start` is `CONFLICT` even when it races the
//! first. A worker thread drains the audio source, writes the take,
//! transcribes through the frozen engine and hands the text over. Every
//! take has a completion of its own, created before its source opens:
//! a stop or cancel waits on that take's completion, so a stop during
//! the open, two stoppers of one take and a start right after the take
//! all see the result that belongs to them.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use dettivo_language::cleanup::CleanupEngine;
use dettivo_language::provider::LocalEngine;
use dettivo_speech::SttEngine;
use dettivo_speech::gate::VoiceDetector;

pub(crate) mod while_recording;

use crate::finish::{Completion, Exit, Outcome, SharedState, finish_shared};
use crate::source::SourceFactory;
use crate::worker::Worker;
use crate::{
    Archive, Inserter, Policy, Publisher, SessionError, SessionTarget, State, StateChange,
    Transcript,
};

/// The public view of the active session.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The job id.
    pub job_id: String,
    /// Where it stands.
    pub state: State,
    /// Progress in `[0, 1]`: recording seconds over the maximum, then the
    /// transcription steps.
    pub progress: f64,
    /// The frozen policy.
    pub policy: Policy,
    /// The failure reason when `Failed`.
    pub error: Option<String>,
    /// When the press that started it arrived.
    pub started: Instant,
    /// The window captured at start, handed to the inserter as the guard.
    pub target: Option<SessionTarget>,
}

pub(crate) struct Active {
    pub(crate) snapshot: Snapshot,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) cancel: Arc<AtomicBool>,
    /// The stop asked for the text alone (`dictation stop --print`):
    /// nothing is inserted.
    pub(crate) route: Arc<crate::deliver::Route>,
    pub(crate) engine: Arc<dyn SttEngine>,
    pub(crate) worker: Option<std::thread::JoinHandle<()>>,
    pub(crate) completion: Arc<Completion>,
    /// When the release that stopped the take arrived; the worker records
    /// the release tail from it.
    pub(crate) released: Arc<OnceLock<Instant>>,
    /// The take ends as a tap, not as a cancel.
    pub(crate) tap: Arc<AtomicBool>,
    /// The take began to end: its terminal state is being published.
    pub(crate) ending: bool,
    /// The take listens for its stop phrase (ADR 0108).
    pub(crate) hands_free: Arc<AtomicBool>,
}

/// The session service.
pub struct Session {
    active: Arc<Mutex<Option<Active>>>,
    last: Arc<Mutex<Option<Transcript>>>,
    counter: AtomicU64,
    sessions_dir: PathBuf,
    publisher: Arc<dyn Publisher>,
    inserter: Arc<dyn Inserter>,
    archive: Option<Arc<dyn Archive>>,
    /// The daemon's local language model engine, frozen per session at
    /// its start (ADR 0026).
    local_llm: Mutex<Option<Arc<dyn LocalEngine>>>,
    /// The daemon's cleanup tagger, frozen per session at its start
    /// (ADR 0110); without it Polish runs its rules.
    cleanup: Mutex<Option<Arc<dyn CleanupEngine>>>,
    /// The voice activity pass of the speech gate, frozen per session at
    /// its start; without it the level stage decides alone.
    vad: Mutex<Option<Arc<dyn VoiceDetector>>>,
    /// A hold-key release still waiting to be settled ([`Session::release_waiting`]).
    release_waiting: Arc<Mutex<Vec<Instant>>>,
}

impl Session {
    /// A service that keeps takes under `sessions_dir/<job_id>/`.
    pub fn new(
        sessions_dir: PathBuf,
        publisher: Arc<dyn Publisher>,
        inserter: Arc<dyn Inserter>,
    ) -> Self {
        Self {
            active: Arc::new(Mutex::new(None)),
            last: Arc::new(Mutex::new(None)),
            counter: AtomicU64::new(0),
            sessions_dir,
            publisher,
            inserter,
            archive: None,
            local_llm: Mutex::new(None),
            cleanup: Mutex::new(None),
            vad: Mutex::new(None),
            release_waiting: Arc::default(),
        }
    }

    /// Installs (or clears) the voice activity pass; a session starting
    /// afterwards freezes it.
    pub fn set_vad(&self, vad: Option<Arc<dyn VoiceDetector>>) {
        *self.vad.lock().unwrap_or_else(|p| p.into_inner()) = vad;
    }

    /// Installs (or clears) the local language model engine the Enhanced
    /// pass reaches; a session starting afterwards freezes it.
    pub fn set_local_llm(&self, engine: Option<Arc<dyn LocalEngine>>) {
        *self.local_llm.lock().unwrap_or_else(|p| p.into_inner()) = engine;
    }

    /// Installs (or clears) the cleanup tagger the Polish pass runs; a
    /// session starting afterwards freezes it.
    pub fn set_cleanup(&self, engine: Option<Arc<dyn CleanupEngine>>) {
        *self.cleanup.lock().unwrap_or_else(|p| p.into_inner()) = engine;
    }

    /// Replaces the inserter (S-08 swaps in the backend chain).
    pub fn set_inserter(&mut self, inserter: Arc<dyn Inserter>) {
        self.inserter = inserter;
    }

    /// Installs the archive every finished transcript is handed to.
    pub fn set_archive(&mut self, archive: Arc<dyn Archive>) {
        self.archive = Some(archive);
    }

    /// The inserter in force.
    pub fn inserter(&self) -> Arc<dyn Inserter> {
        self.inserter.clone()
    }

    /// Notes a hold-key release that arrived `at` and waits behind a
    /// slow start or discard (noting it twice keeps one); `settled` once
    /// the hold key acted on it. While one that would make the take a tap
    /// waits, the take's speech check does not start (ADR 0097: a tap
    /// never reaches the detector).
    pub fn release_waiting(&self, at: Instant) {
        let mut waiting = self
            .release_waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !waiting.contains(&at) {
            waiting.push(at);
        }
    }

    /// The release that arrived `at` acted; it no longer holds the check.
    pub fn release_settled(&self, at: Instant) {
        self.release_waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|w| *w != at);
    }

    /// Starts a session for a press that arrived at `pressed_at`: the
    /// active flag is taken under the lock before the source opens, so a
    /// concurrent start sees `Active`. The engine and the source are the
    /// caller's (frozen for this session).
    pub fn start(
        &self,
        policy: Policy,
        engine: Arc<dyn SttEngine>,
        source: Arc<dyn SourceFactory>,
        target: Option<SessionTarget>,
        pressed_at: Instant,
    ) -> Result<Snapshot, SessionError> {
        if dettivo_language::pipeline::Mode::parse(&policy.mode).is_none() {
            return Err(SessionError::ModeUnknown(policy.mode));
        }
        if !policy.model_path.is_file() {
            return Err(SessionError::ModelMissing {
                model: format!("{}/{}", policy.provider, policy.model),
                recommended_action: format!(
                    "run `dettivo speech download --model {}`",
                    policy.model
                ),
            });
        }
        let mut guard = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_some() {
            return Err(SessionError::Active);
        }
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let job_id = format!("job_dict_{n}");
        let snapshot = Snapshot {
            job_id: job_id.clone(),
            state: State::Recording,
            progress: 0.0,
            policy: policy.clone(),
            error: None,
            started: pressed_at,
            target: target.clone(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let route = Arc::new(crate::deliver::Route::default());
        let completion = Arc::new(Completion::default());
        let released = Arc::new(OnceLock::new());
        let tap = Arc::new(AtomicBool::new(false));
        let hands_free = Arc::new(AtomicBool::new(false));
        // The slot is taken now, with this take's completion; the worker
        // fills in the rest.
        *guard = Some(Active {
            snapshot: snapshot.clone(),
            stop: stop.clone(),
            cancel: cancel.clone(),
            route: route.clone(),
            engine: engine.clone(),
            worker: None,
            completion: completion.clone(),
            released: released.clone(),
            tap: tap.clone(),
            ending: false,
            hands_free: hands_free.clone(),
        });
        drop(guard);
        let shared = self.shared(completion);

        let opened = source.open(policy.level_interval_ms);
        let src = match opened {
            Ok(s) => s,
            Err(e) => {
                finish_shared(
                    &shared,
                    &*self.publisher,
                    &job_id,
                    State::Recording,
                    Exit::Failed(format!("capture: {e}")),
                    None,
                );
                return Err(SessionError::Audio(e));
            }
        };
        self.publisher.state(&StateChange::plain(
            &job_id,
            State::Recording,
            State::Idle,
            None,
        ));
        tracing::info!(job = %job_id, provider = %policy.provider, model = %policy.model, "dictation started");
        let ctx = Worker {
            job_id: job_id.clone(),
            policy,
            engine,
            stop,
            cancel,
            released,
            tap,
            hands_free,
            pressed: pressed_at,
            release_waiting: self.release_waiting.clone(),
            route,
            dir: self.sessions_dir.join(&job_id),
            publisher: self.publisher.clone(),
            inserter: self.inserter.clone(),
            archive: self.archive.clone(),
            target,
            local_llm: self
                .local_llm
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
            cleanup: self
                .cleanup
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
            vad: self.vad.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        };
        let worker_shared = shared.clone();
        let handle = match std::thread::Builder::new()
            .name(format!("dictation-{n}"))
            .spawn(move || ctx.run(src, worker_shared))
        {
            Ok(h) => h,
            Err(e) => {
                // The slot is freed and the exit reported, like a capture
                // that could not open; otherwise every later start would
                // see an active session that never ran.
                finish_shared(
                    &shared,
                    &*self.publisher,
                    &job_id,
                    State::Recording,
                    Exit::Failed(format!("session thread: {e}")),
                    None,
                );
                return Err(SessionError::Audio(format!("session thread: {e}")));
            }
        };
        if let Some(a) = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_mut()
        {
            a.worker = Some(handle);
        }
        Ok(snapshot)
    }

    /// Asks the session to stop recording and finish now; waits for this
    /// take's result, whether the stop lands while the source is still
    /// opening or beside another stopper.
    pub fn stop(&self) -> Result<Transcript, SessionError> {
        self.stop_expected(None, Instant::now())
    }

    /// Stops only the named active take when supplied, never a
    /// replacement, for a release that arrived at `released_at`. The take
    /// keeps recording for the policy's release tail. A release sooner
    /// than the policy's minimum hold after the press is a tap: the take
    /// ends `cancelled` with reason `tap` and reaches no engine.
    pub fn stop_expected(
        &self,
        expected_job_id: Option<&str>,
        released_at: Instant,
    ) -> Result<Transcript, SessionError> {
        self.stop_with(expected_job_id, released_at, false)
    }

    /// Stops the take as [`stop_expected`](Self::stop_expected) does and
    /// finishes it without inserting: the transcript carries the text and
    /// an insertion of outcome `printed` (`dictation stop --print`).
    pub fn stop_print(&self, released_at: Instant) -> Result<Transcript, SessionError> {
        self.stop_with(None, released_at, true)
    }

    fn stop_with(
        &self,
        expected_job_id: Option<&str>,
        released_at: Instant,
        print: bool,
    ) -> Result<Transcript, SessionError> {
        let (worker, completion) = {
            let mut g = self.active.lock().unwrap_or_else(|p| p.into_inner());
            let Some(a) = g.as_mut() else {
                return Err(SessionError::NoSession);
            };
            if expected_job_id.is_some_and(|id| id != a.snapshot.job_id) {
                return Err(SessionError::NoSession);
            }
            if print && !a.route.print() {
                return Err(SessionError::Delivering);
            }
            let held = released_at.saturating_duration_since(a.snapshot.started);
            if held < a.snapshot.policy.min_hold {
                a.tap.store(true, Ordering::Relaxed);
                a.cancel.store(true, Ordering::Relaxed);
            } else {
                let _ = a.released.set(released_at);
            }
            a.stop.store(true, Ordering::Relaxed);
            (a.worker.take(), a.completion.clone())
        };
        Self::await_take(worker, &completion);
        match completion.wait() {
            Outcome::Completed(t) => Ok(*t),
            Outcome::Cancelled => Err(SessionError::Cancelled),
            Outcome::Silence => Err(SessionError::NoSpeech),
            Outcome::Failed(r) => Err(SessionError::Failed(r)),
        }
    }

    /// Cancels the session in any state; nothing is kept. Waits for the
    /// take to end.
    pub fn cancel(&self) -> Result<Snapshot, SessionError> {
        self.cancel_expected(None)
    }

    /// Cancels only the named job when supplied. A replaced job is absent.
    pub fn cancel_expected(&self, expected_job_id: Option<&str>) -> Result<Snapshot, SessionError> {
        self.end_early(expected_job_id, false)
    }

    /// Drops the named take as a tap: it ends `cancelled` with reason
    /// `tap`, plays no stop cue and keeps nothing.
    pub fn discard_tap(&self, expected_job_id: &str) -> Result<Snapshot, SessionError> {
        self.end_early(Some(expected_job_id), true)
    }

    fn end_early(
        &self,
        expected_job_id: Option<&str>,
        tap: bool,
    ) -> Result<Snapshot, SessionError> {
        let (worker, snapshot, completion) = {
            let mut g = self.active.lock().unwrap_or_else(|p| p.into_inner());
            let Some(a) = g.as_mut() else {
                return Err(SessionError::NoSession);
            };
            if expected_job_id.is_some_and(|id| id != a.snapshot.job_id) {
                return Err(SessionError::NoSession);
            }
            a.tap.store(tap, Ordering::Relaxed);
            a.cancel.store(true, Ordering::Relaxed);
            a.stop.store(true, Ordering::Relaxed);
            a.engine.cancel();
            (a.worker.take(), a.snapshot.clone(), a.completion.clone())
        };
        Self::await_take(worker, &completion);
        let outcome = completion.wait();
        // The worker had already handed the text over when the cancel
        // arrived: the session completed, so there was none to cancel.
        if matches!(outcome, Outcome::Completed(_)) {
            return Err(SessionError::NoSession);
        }
        Ok(Snapshot {
            state: State::Cancelled,
            ..snapshot
        })
    }

    /// Joins the worker when this caller holds its handle; a worker that
    /// ended without completing its take (a panic) completes it failed,
    /// so no stopper waits forever.
    fn await_take(worker: Option<std::thread::JoinHandle<()>>, completion: &Completion) {
        if let Some(w) = worker {
            let _ = w.join();
            completion.set(Outcome::Failed(
                "the session worker ended without a result".into(),
            ));
        }
    }

    /// The active session, if any.
    pub fn snapshot(&self) -> Option<Snapshot> {
        self.active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|a| a.snapshot.clone())
    }

    /// The last finished transcript.
    pub fn last(&self) -> Option<Transcript> {
        self.last.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Hands the last transcript to the inserter again.
    pub fn reinsert_last(&self) -> Result<Transcript, SessionError> {
        let mut t = self.last().ok_or(SessionError::NoTranscript)?;
        let result = self.inserter.insert(&t.text, None);
        t.insertion = Some(result);
        *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Some(t.clone());
        Ok(t)
    }
}

impl Session {
    fn shared(&self, completion: Arc<Completion>) -> SharedState {
        SharedState {
            active: self.active.clone(),
            last: self.last.clone(),
            completion,
        }
    }
}
