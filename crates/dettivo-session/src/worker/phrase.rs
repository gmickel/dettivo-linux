//! The stop phrase during a hands-free take (ADR 0108): a thread keeps a
//! copy of the take as it is captured and, at each pause after speech,
//! decodes the last [`SPAN`] through the take's engine. When the decoded
//! text ends with `[dictation] stop_phrase`, the take ends as if released
//! there; the worker leaves the phrase out of the text. A pause is
//! [`PAUSE`] of windows quieter than the silence floor, or 25 dB under the
//! loudest window of the take so far, whichever is louder, so a noisy room
//! still pauses. The thread decodes only while the take is hands-free (a
//! toggle, or a hold take a double tap locked), and never after the
//! release. The recording loop only sends to it and never waits.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dettivo_speech::SttEngine;
use dettivo_speech::gate::{SAMPLE_RATE, loudest_window_dbfs, pad_for_engine};

use super::held::Request;

/// The quiet after speech that asks for a decode.
pub(crate) const PAUSE: Duration = Duration::from_millis(400);
/// How much of the take's end a decode hears.
pub(crate) const SPAN: Duration = Duration::from_secs(4);
/// Delay before retrying a pause decode that failed with an engine error.
const RETRY_BACKOFF: Duration = Duration::from_millis(200);
/// Maximum decode attempts for a single pause when the engine keeps failing.
const MAX_PAUSE_ATTEMPTS: u8 = 3;
/// A window this far under the take's loudest counts as quiet.
const BELOW_LOUDEST_DB: f32 = 25.0;
/// The level window, 30 ms as the gate's.
const WINDOW: usize = SAMPLE_RATE as usize * 30 / 1000;

fn samples(d: Duration) -> usize {
    (d.as_millis() as usize) * SAMPLE_RATE as usize / 1000
}

/// Finds the pauses after speech in a growing take.
#[derive(Debug)]
pub(crate) struct Pauses {
    floor: f32,
    loudest: Option<f32>,
    /// Samples judged, in whole windows.
    judged: usize,
    /// Where the last loud window ends.
    voice_end: usize,
    /// The voice end the last decode covered.
    decoded: usize,
    /// The `decoded` watermark before the last [`due`](Self::due), so a failed
    /// decode can be retried for the same pause.
    prev_decoded: usize,
}

impl Pauses {
    pub(crate) fn new(silence_dbfs: f32) -> Self {
        Self {
            floor: silence_dbfs,
            loudest: None,
            judged: 0,
            voice_end: 0,
            decoded: 0,
            prev_decoded: 0,
        }
    }

    /// Judges the new windows of `take`; `true` when speech since the last
    /// decode has been followed by a [`PAUSE`] and a decode is due.
    pub(crate) fn due(&mut self, take: &[i16]) -> bool {
        self.judge(take);
        let paused = self.judged.saturating_sub(self.voice_end) >= samples(PAUSE);
        if self.voice_end > self.decoded && paused {
            self.prev_decoded = self.decoded;
            self.decoded = self.voice_end;
            return true;
        }
        false
    }

    /// Restores the pre-decode watermark so a failed check on this pause can
    /// be retried after a brief backoff.
    pub(crate) fn retry(&mut self) {
        self.decoded = self.prev_decoded;
    }

    pub(crate) fn voice_end(&self) -> usize {
        self.voice_end
    }

    /// Judges the new windows of `take`; `true` when speech came after the
    /// first `at` samples, so a decode of them no longer hears the take's
    /// last words.
    pub(crate) fn spoke_after(&mut self, take: &[i16], at: usize) -> bool {
        self.judge(take);
        self.voice_end > at
    }

    fn judge(&mut self, take: &[i16]) {
        while self.judged + WINDOW <= take.len() {
            let window = &take[self.judged..self.judged + WINDOW];
            self.judged += WINDOW;
            let Some(db) = loudest_window_dbfs(window, SAMPLE_RATE) else {
                continue;
            };
            let quiet = self
                .loudest
                .map_or(self.floor, |l| self.floor.max(l - BELOW_LOUDEST_DB));
            if db >= quiet {
                self.voice_end = self.judged;
                self.loudest = Some(self.loudest.map_or(db, |l| l.max(db)));
            }
        }
    }
}

/// One take's stop-phrase watch, running beside the capture.
pub(crate) struct StopWatch {
    tx: Option<Sender<Vec<i16>>>,
    released: Arc<AtomicBool>,
    heard: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StopWatch {
    /// Starts the thread for `phrase`; it decodes only while `hands_free`.
    pub(crate) fn start(
        engine: Arc<dyn SttEngine>,
        request: Request,
        phrase: String,
        hands_free: Arc<AtomicBool>,
        silence_dbfs: f32,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Vec<i16>>();
        let released = Arc::new(AtomicBool::new(false));
        let heard = Arc::new(AtomicBool::new(false));
        let (stop, found) = (released.clone(), heard.clone());
        let parakeet = engine.provider() == "parakeet";
        let thread = std::thread::Builder::new()
            .name("dictation-stop-phrase".into())
            .spawn(move || {
                let mut pcm: Vec<i16> = Vec::new();
                let mut pauses = Pauses::new(silence_dbfs);
                let mut retry_after: Option<Instant> = None;
                let mut failed_voice_end: usize = 0;
                let mut failed_attempts: u8 = 0;
                loop {
                    match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(chunk) => pcm.extend_from_slice(&chunk),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    while let Ok(chunk) = rx.try_recv() {
                        pcm.extend_from_slice(&chunk);
                    }
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if retry_after.is_some_and(|until| Instant::now() < until) {
                        continue;
                    }
                    retry_after = None;
                    // A pause while the key is held is skipped, not kept
                    // for a lock that comes later.
                    if !pauses.due(&pcm) || !hands_free.load(Ordering::Relaxed) {
                        continue;
                    }
                    let pause_end = pauses.voice_end();
                    let (from, at) = (pcm.len().saturating_sub(samples(SPAN)), pcm.len());
                    let clip = pad_for_engine(pcm[from..].to_vec(), parakeet, SAMPLE_RATE);
                    let heard = engine.recognize(request(clip), Duration::from_secs(30));
                    // Speech that came while the engine worked means the
                    // phrase is no longer the take's last words.
                    while let Ok(chunk) = rx.try_recv() {
                        pcm.extend_from_slice(&chunk);
                    }
                    let resumed = pauses.spoke_after(&pcm, at);
                    match heard {
                        Ok(r) if resumed => {
                            failed_attempts = 0;
                            tracing::debug!(
                                matched = dettivo_language::phrase::ends_with(&r.text, &phrase),
                                "stop phrase check outrun by new speech"
                            );
                        }
                        Ok(r) if dettivo_language::phrase::ends_with(&r.text, &phrase) => {
                            tracing::info!("dictation stop phrase heard");
                            found.store(true, Ordering::Relaxed);
                            break;
                        }
                        Ok(_) => {
                            failed_attempts = 0;
                        }
                        Err(e) => {
                            tracing::debug!(error = %e, "stop phrase decode failed");
                            if !resumed && !stop.load(Ordering::Relaxed) {
                                if failed_voice_end != pause_end {
                                    failed_voice_end = pause_end;
                                    failed_attempts = 0;
                                }
                                failed_attempts = failed_attempts.saturating_add(1);
                                if failed_attempts < MAX_PAUSE_ATTEMPTS {
                                    pauses.retry();
                                    retry_after = Some(Instant::now() + RETRY_BACKOFF);
                                }
                            }
                        }
                    }
                }
            })
            .inspect_err(|e| tracing::warn!(error = %e, "stop phrase watch did not start"))
            .ok();
        Self {
            tx: Some(tx),
            released,
            heard,
            thread,
        }
    }

    /// Queues the take's next captured samples.
    pub(crate) fn feed(&self, pcm: &[i16]) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(pcm.to_vec());
        }
    }

    /// True once the take's last words were the stop phrase.
    pub(crate) fn heard(&self) -> bool {
        self.heard.load(Ordering::Relaxed)
    }

    /// The take is ending: no decode starts after the one running.
    pub(crate) fn release(&self) {
        self.released.store(true, Ordering::Relaxed);
    }
}

impl Drop for StopWatch {
    /// Waits for a decode still running, so the next take's requests
    /// never queue behind it unseen.
    fn drop(&mut self) {
        self.release();
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech(ms: usize) -> Vec<i16> {
        (0..ms * 16)
            .map(|i| if i % 16 < 8 { 3_000 } else { -3_000 })
            .collect()
    }

    fn hum(ms: usize, level: i16) -> Vec<i16> {
        (0..ms * 16)
            .map(|i| if i % 32 < 16 { level } else { -level })
            .collect()
    }

    #[test]
    fn a_pause_after_speech_asks_for_one_decode() {
        let mut p = Pauses::new(-50.0);
        let mut take = speech(1_000);
        assert!(!p.due(&take), "still speaking");
        take.extend(hum(300, 0));
        assert!(!p.due(&take), "a pause shorter than PAUSE");
        take.extend(hum(200, 0));
        assert!(p.due(&take), "the pause reached PAUSE");
        take.extend(hum(1_000, 0));
        assert!(!p.due(&take), "silence alone asks again for nothing");
        take.extend(speech(500));
        take.extend(hum(500, 0));
        assert!(p.due(&take), "new speech, new pause");
    }

    #[test]
    fn a_room_louder_than_the_floor_still_pauses_under_the_speech() {
        // A hum at about -50 dBFS over a floor lowered to -60 dBFS, and
        // speech near -21 dBFS.
        let mut p = Pauses::new(-60.0);
        let mut take = hum(300, 104);
        take.extend(speech(1_000));
        take.extend(hum(500, 104));
        assert!(p.due(&take));
    }

    #[test]
    fn speech_after_a_decoded_pause_outruns_it() {
        let mut p = Pauses::new(-50.0);
        let mut take = speech(1_000);
        take.extend(hum(500, 0));
        assert!(p.due(&take));
        let at = take.len();
        take.extend(hum(200, 0));
        assert!(!p.spoke_after(&take, at), "only silence since the decode");
        take.extend(speech(300));
        assert!(p.spoke_after(&take, at), "the user kept talking");
    }

    #[test]
    fn silence_alone_never_asks() {
        let mut p = Pauses::new(-50.0);
        assert!(!p.due(&hum(3_000, 0)));
    }

    #[test]
    fn a_failed_stop_phrase_decode_retries_the_same_pause() {
        use dettivo_speech::{Capabilities, EngineError, PreloadSource, RecognizeRequest};
        use std::sync::atomic::AtomicUsize;

        struct FlakyEngine(AtomicUsize);
        impl SttEngine for FlakyEngine {
            fn provider(&self) -> &str {
                "whisper"
            }
            fn capabilities(&self) -> Capabilities {
                Capabilities {
                    supports_timestamps: false,
                    supports_streaming: false,
                    supported_languages: vec!["en".into()],
                    max_duration_seconds: 300,
                    supports_custom_vocabulary: false,
                    supports_model_deletion: true,
                }
            }
            fn preload(&self, _: PreloadSource) -> Result<(), EngineError> {
                Ok(())
            }
            fn recognize(
                &self,
                request: RecognizeRequest,
                _timeout: Duration,
            ) -> Result<dettivo_engine_proto::RecognizeResult, EngineError> {
                let n = self.0.fetch_add(1, Ordering::Relaxed);
                if n == 0 {
                    Err(EngineError::Engine {
                        code: "transient".into(),
                        message: "busy".into(),
                    })
                } else {
                    Ok(dettivo_engine_proto::RecognizeResult {
                        text: "hello stop recording".into(),
                        language: request.language,
                        segments: Vec::new(),
                        duration_ms: request.pcm.len() as u64 * 1000 / 16_000,
                        backend: dettivo_engine_proto::Backend::Cpu,
                    })
                }
            }
            fn cancel(&self) {}
            fn backend(&self) -> Option<dettivo_engine_proto::Backend> {
                Some(dettivo_engine_proto::Backend::Cpu)
            }
        }

        let engine = Arc::new(FlakyEngine(AtomicUsize::new(0)));
        let hands_free = Arc::new(AtomicBool::new(true));
        let req: Request = Box::new(|pcm| RecognizeRequest {
            pcm,
            language: "en".into(),
            prompt: None,
            vocabulary: None,
            timestamps: false,
        });
        let watch = StopWatch::start(
            engine.clone(),
            req,
            "stop recording".into(),
            hands_free,
            -50.0,
        );
        let mut audio = speech(800);
        audio.extend(hum(500, 0));
        watch.feed(&audio);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !watch.heard() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            watch.heard(),
            "retry on the same pause must catch the phrase"
        );
        assert_eq!(engine.0.load(Ordering::Relaxed), 2);
    }
}
