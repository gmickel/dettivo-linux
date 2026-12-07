//! A dictation beside a meeting (`[meetings] dictation_overlap`): under
//! `exclude` the meeting's microphone track is silence for the dictation's
//! span, from 450 ms before the press to the end of the take, so the
//! words dictated into another window never reach the meeting's takes,
//! live transcript, finalisation or speaker pass. The system track is
//! untouched.
//!
//! The span starts before anyone could know it, so the worker holds each
//! microphone chunk back for [`HOLDBACK`] and silences, by capture time,
//! the samples a span covers before the chunk is written. Each settled
//! span is journaled as `dictation_excluded` with its bounds on the
//! meeting clock, and `metadata.json` lists them as `dictation_spans`.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::Track;
use crate::journal::{self, Journal};
use crate::machine::Shared;
use crate::worker::{TrackState, Worker};

/// How long a microphone chunk waits before it is written while dictation
/// is excluded: the 450 ms pre-roll a span reaches back plus the time a
/// dictation start takes to mark it.
pub const HOLDBACK: Duration = Duration::from_millis(1000);

/// How far a span's end reaches past the moment the dictation's capture
/// stopped: a chunk is stamped when the capture delivers it, at most one
/// PipeWire quantum after its last sample was captured (21 ms at the
/// default 1024 frames at 48 kHz, 43 ms at 2048), so a chunk captured
/// before the end can carry a stamp past it.
pub const END_MARGIN: Duration = Duration::from_millis(50);

/// The journal event of one excluded span.
pub const EXCLUDED: &str = "dictation_excluded";

const NANOS_PER_SAMPLE: u128 = 1_000_000_000 / dettivo_audio::SAMPLE_RATE as u128;

#[derive(Debug, Clone, Copy)]
struct Span {
    start: Instant,
    end: Option<Instant>,
    /// `None` while `dictation.start` is still running; `Some(at)` once started,
    /// where `at` is when the take clears `min_hold` and can no longer be a tap.
    commit_after: Option<Instant>,
    journaled: bool,
}

impl Span {
    fn committed(&self, now: Instant) -> bool {
        self.commit_after
            .is_some_and(|at| now >= at || self.end.is_some())
    }
}

/// The dictation spans of one meeting, shared by the worker and the link.
#[derive(Debug, Clone, Default)]
pub(crate) struct Spans(Arc<Mutex<Vec<Span>>>);

impl Spans {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Span>) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }

    fn begin(&self, start: Instant) {
        self.with(|spans| {
            if !spans.iter().any(|s| s.end.is_none()) {
                spans.push(Span {
                    start,
                    end: None,
                    commit_after: None,
                    journaled: false,
                });
            }
        });
    }

    fn commit(&self, at: Instant) {
        self.with(|spans| {
            if let Some(s) = spans.last_mut().filter(|s| s.commit_after.is_none()) {
                s.commit_after = Some(at);
            }
        });
    }

    fn end(&self, at: Instant) {
        self.with(|spans| {
            if let Some(s) = spans.iter_mut().find(|s| s.end.is_none()) {
                s.end = Some(at.max(s.start));
            }
        });
    }

    /// The earliest start of a span that is still uncommitted at `now`
    /// (starting up or within its tap window).
    fn pending_start(&self, now: Instant) -> Option<Instant> {
        self.with(|spans| {
            spans
                .iter()
                .filter(|s| !s.committed(now))
                .map(|s| s.start)
                .min()
        })
    }

    /// Forgets the newest span unless it is journaled: a capture that
    /// failed to open ended it through `failed` before the start's error
    /// discards it, and the holdback still holds its chunks.
    fn discard(&self) {
        self.with(|spans| {
            if spans.last().is_some_and(|s| !s.journaled) {
                spans.pop();
            }
        });
    }

    /// Zeroes the samples of `pcm`, whose last sample was captured at
    /// `at`, that a committed span covers at `now`.
    pub(crate) fn silence(&self, pcm: &mut [i16], at: Instant, now: Instant) {
        let len = pcm.len();
        let first_at_or_after = |t: Instant| -> usize {
            if t > at {
                return len;
            }
            let back = (at.duration_since(t).as_nanos() / NANOS_PER_SAMPLE) as usize;
            len.saturating_sub(1).saturating_sub(back)
        };
        self.with(|spans| {
            for s in spans.iter().filter(|s| s.committed(now)) {
                let from = first_at_or_after(s.start);
                let to = s.end.map_or(len, first_at_or_after);
                if from < to {
                    pcm[from..to].fill(0);
                }
            }
        });
    }

    /// The spans that ended by `horizon` and are not journaled yet, now
    /// marked; `close` (the capture is over) first ends any committed open
    /// span at `horizon` and settles every committed span.
    fn settled(&self, horizon: Instant, close: bool, now: Instant) -> Vec<(Instant, Instant)> {
        self.with(|spans| {
            let mut out = Vec::new();
            for s in spans.iter_mut() {
                if !s.committed(now) {
                    continue;
                }
                if close && s.end.is_none() {
                    s.end = Some(horizon.max(s.start));
                }
                if let Some(end) = s.end.filter(|e| !s.journaled && (close || *e <= horizon)) {
                    s.journaled = true;
                    out.push((s.start, end));
                }
            }
            out
        })
    }
}

/// Microphone chunks waiting out [`HOLDBACK`], oldest first, each with
/// the capture time of its last sample.
#[derive(Debug, Default)]
pub(crate) struct Held(VecDeque<(Vec<i16>, Instant)>);

/// Which held chunks [`Worker::release_held`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Release {
    /// Those the holdback has passed.
    Due,
    /// Every one, into the take a device switch closes.
    All,
    /// Every one, and an open span ends now: the capture is over.
    End,
}

/// The meeting's side of a dictation that runs beside it, for the
/// daemon's dictation service and its feedback.
#[derive(Clone)]
pub struct DictationLink {
    pub(crate) active: Shared,
}

impl DictationLink {
    fn spans(&self) -> Option<Spans> {
        let g = self.active.lock().unwrap_or_else(|p| p.into_inner());
        g.as_ref()
            .filter(|a| a.snapshot.capturing)
            .and_then(|a| a.spans.clone())
    }

    /// True while a meeting's streams record.
    pub fn capturing(&self) -> bool {
        let g = self.active.lock().unwrap_or_else(|p| p.into_inner());
        g.as_ref().is_some_and(|a| a.snapshot.capturing)
    }

    /// Marks a dictation whose take may reach back to `from`; true when a
    /// capturing meeting excludes it.
    pub fn began(&self, from: Instant) -> bool {
        self.spans().map(|s| s.begin(from)).is_some()
    }

    /// Commits the open dictation span once `at` (`pressed_at + min_hold`) has
    /// passed so a tap or failed start never zeroes meeting speech.
    pub fn committed(&self, at: Instant) {
        if let Some(s) = self.spans() {
            s.commit(at);
        }
    }

    /// Ends the marked dictation at `at`, once its capture stopped, plus
    /// [`END_MARGIN`].
    pub fn ended(&self, at: Instant) {
        if let Some(s) = self.spans() {
            s.end(at + END_MARGIN);
        }
    }

    /// Forgets the marked dictation: a tap, or a start that failed.
    pub fn discarded(&self) {
        if let Some(s) = self.spans() {
            s.discard();
        }
    }
}

/// The excluded spans journaled under `dir`, as (start, end) on the
/// meeting clock in milliseconds.
pub fn excluded_spans(dir: &Path) -> Vec<(u64, u64)> {
    let field = |detail: &str, key: &str| -> Option<u64> {
        detail
            .split_whitespace()
            .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
    };
    journal::read(&dir.join(crate::JOURNAL_FILE))
        .into_iter()
        .filter(|e| e.event == EXCLUDED)
        .filter_map(|e| {
            let d = e.detail?;
            Some((field(&d, "start_ms")?, field(&d, "end_ms")?))
        })
        .collect()
}

impl Worker {
    /// Writes one chunk to its take and the live transcriber; a take that
    /// cannot be written ends the meeting failed.
    pub(crate) fn write_pcm(
        &self,
        t: &mut TrackState,
        samples: Vec<i16>,
        journal: &Journal,
    ) -> Result<(), String> {
        if let Err(e) = t.writer.write(&samples) {
            let reason = format!("{} take: {e}", t.track.prefix());
            journal.record("error", Some(t.track), None, Some(reason.clone()));
            return Err(reason);
        }
        if let Some(live) = &self.live {
            live.send(crate::live::Command::Pcm(t.track, samples));
        }
        Ok(())
    }

    /// A captured chunk: the microphone's waits out the holdback while
    /// dictation is excluded, everything else is written now.
    pub(crate) fn captured(
        &self,
        t: &mut TrackState,
        samples: Vec<i16>,
        at: Instant,
        journal: &Journal,
    ) -> Result<(), String> {
        if t.track == Track::Microphone && self.spans.is_some() {
            t.held.0.push_back((samples, at));
            return Ok(());
        }
        self.write_pcm(t, samples, journal)
    }

    /// Writes the held microphone chunks `release` names with the spans
    /// silenced, and journals the spans that are settled.
    pub(crate) fn release_held(
        &self,
        t: &mut TrackState,
        journal: &Journal,
        release: Release,
    ) -> Result<(), String> {
        let all = release != Release::Due;
        let Some(spans) = &self.spans else {
            return Ok(());
        };
        let now = Instant::now();
        let horizon = if all {
            Some(now)
        } else {
            now.checked_sub(HOLDBACK)
        };
        let Some(horizon) = horizon else {
            return Ok(());
        };
        let pending = (!all).then(|| spans.pending_start(now)).flatten();
        while let Some((_, at)) = t.held.0.front() {
            if !all && (*at > horizon || pending.is_some_and(|start| *at >= start)) {
                break;
            }
            let Some((mut pcm, at)) = t.held.0.pop_front() else {
                break;
            };
            spans.silence(&mut pcm, at, now);
            self.write_pcm(t, pcm, journal)?;
        }
        let ms = |i: Instant| i.saturating_duration_since(self.clock).as_millis();
        for (start, end) in spans.settled(horizon, release == Release::End, now) {
            journal.record(
                EXCLUDED,
                Some(Track::Microphone),
                None,
                Some(format!("start_ms={} end_ms={}", ms(start), ms(end))),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_span_silences_exactly_the_samples_it_covers_by_capture_time() {
        let spans = Spans::default();
        let t0 = Instant::now();
        // 100 ms of samples whose last (index 1599) was captured at
        // t0 + 100 ms, so sample i was captured at t0 + (i + 1) / 16 ms.
        let at = t0 + ms(100);
        spans.begin(t0 + ms(25));
        spans.commit(t0 + ms(25));
        spans.end(t0 + ms(50));
        let mut pcm = vec![7i16; 1600];
        spans.silence(&mut pcm, at, at);
        let zeroed: Vec<usize> = (0..pcm.len()).filter(|&i| pcm[i] == 0).collect();
        assert_eq!(zeroed.first(), Some(&399), "the sample at 25 ms");
        assert_eq!(zeroed.last(), Some(&798), "the last before 50 ms");
        assert_eq!(zeroed.len(), 400);
    }

    #[test]
    fn an_open_span_silences_only_once_committed_and_a_discarded_one_never_does() {
        let spans = Spans::default();
        let t0 = Instant::now();
        spans.begin(t0 + ms(90));
        // Uncommitted (start still running or tap window): never silences,
        // and blocks Due release of overlapping chunks until commit/discard.
        assert_eq!(spans.pending_start(t0 + ms(100)), Some(t0 + ms(90)));
        let mut pcm = vec![7i16; 1600];
        spans.silence(&mut pcm, t0 + ms(100), t0 + ms(100));
        assert!(
            pcm.iter().all(|&s| s == 7),
            "uncommitted span leaves speech intact"
        );

        // Once committed at t0 + 150 ms, silence applies after that instant.
        spans.commit(t0 + ms(150));
        assert_eq!(spans.pending_start(t0 + ms(120)), Some(t0 + ms(90)));
        assert_eq!(spans.pending_start(t0 + ms(150)), None);
        let mut pcm = vec![7i16; 1600];
        spans.silence(&mut pcm, t0 + ms(100), t0 + ms(150));
        assert!(pcm[..1439].iter().all(|&s| s == 7));
        assert!(pcm[1439..].iter().all(|&s| s == 0));

        spans.discard();
        let mut pcm = vec![7i16; 1600];
        spans.silence(&mut pcm, t0 + ms(100), t0 + ms(200));
        assert!(pcm.iter().all(|&s| s == 7));
        assert!(spans.settled(t0 + ms(1000), true, t0 + ms(1000)).is_empty());
        // A start whose capture failed: `failed` calls `end` before `discard`
        // runs, while `commit` was never called. Neither silence nor settle may
        // act on it, so meeting speech stays intact and `discard` drops it.
        spans.begin(t0 + ms(90));
        spans.end(t0 + ms(95));
        assert_eq!(spans.pending_start(t0 + ms(100)), Some(t0 + ms(90)));
        let mut pcm = vec![7i16; 1600];
        spans.silence(&mut pcm, t0 + ms(100), t0 + ms(100));
        assert!(pcm.iter().all(|&s| s == 7), "failed start never zeroes");
        assert!(
            spans
                .settled(t0 + ms(1000), false, t0 + ms(1000))
                .is_empty()
        );
        assert!(spans.settled(t0 + ms(1000), true, t0 + ms(1000)).is_empty());
        spans.discard();
        assert_eq!(spans.pending_start(t0 + ms(100)), None);
        assert!(spans.settled(t0 + ms(1000), true, t0 + ms(1000)).is_empty());
    }

    #[test]
    fn a_span_settles_once_after_the_horizon_passes_its_end() {
        let spans = Spans::default();
        let t0 = Instant::now();
        spans.begin(t0);
        spans.commit(t0);
        assert!(
            spans.settled(t0 + ms(500), false, t0 + ms(500)).is_empty(),
            "still open"
        );
        spans.end(t0 + ms(300));
        assert!(spans.settled(t0 + ms(200), false, t0 + ms(500)).is_empty());
        assert_eq!(
            spans.settled(t0 + ms(400), false, t0 + ms(500)),
            [(t0, t0 + ms(300))]
        );
        assert!(
            spans.settled(t0 + ms(900), true, t0 + ms(900)).is_empty(),
            "journaled once"
        );
    }
}
