//! The stop phrase (ADR 0108): a hands-free take whose last words are
//! `[dictation] stop_phrase` ends at the pause after them and inserts its
//! text without the phrase; a hold-to-talk take never listens for it, and
//! an empty phrase is off.

mod support;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dettivo_audio::Event;
use support::{Recorder, policy, rig, wait_idle};

/// Feeds `ms` of silence in 20 ms chunks, paced as a microphone would.
fn quiet(feed: &support::Feed, ms: u64) {
    for _ in 0..ms / 20 {
        feed.send(Event::pcm(vec![0; 320]));
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn inserted(rec: &Recorder) -> Vec<String> {
    rec.inserted.lock().unwrap().clone()
}

#[test]
fn a_hands_free_take_ends_at_its_stop_phrase_and_leaves_it_out() {
    let (dir, rec, session, engine, feed) = rig("Send the report, stop dictation.");
    let mut p = policy(dir.path(), false);
    p.stop_phrase = "Stop dictation".into();
    let job = session
        .start(p, engine.clone(), feed.clone(), None, Instant::now())
        .unwrap()
        .job_id;
    assert!(session.set_hands_free(&job));
    feed.speak(1_000);
    quiet(&feed, 1_000);
    wait_idle(&session);
    assert_eq!(inserted(&rec), ["Send the report"]);
    assert!(
        engine.calls.load(Ordering::Relaxed) >= 2,
        "a watch decode and the take's"
    );
    assert!(!session.set_hands_free(&job), "the take is over");
}

#[test]
fn a_hold_to_talk_take_never_listens_for_the_phrase() {
    let (dir, rec, session, engine, feed) = rig("Send the report, stop dictation.");
    let mut p = policy(dir.path(), false);
    p.stop_phrase = "stop dictation".into();
    session
        .start(p, engine.clone(), feed.clone(), None, Instant::now())
        .unwrap();
    feed.speak(1_000);
    quiet(&feed, 1_000);
    assert!(session.snapshot().is_some(), "still recording");
    assert_eq!(engine.calls.load(Ordering::Relaxed), 0, "no watch decode");
    let transcript = session.stop().unwrap();
    assert_eq!(transcript.text, "Send the report, stop dictation.");
    assert_eq!(inserted(&rec), ["Send the report, stop dictation."]);
}

#[test]
fn a_hands_free_take_stopped_by_the_key_still_drops_a_trailing_phrase() {
    let (dir, rec, session, engine, feed) = rig("Stop dictation.");
    let mut p = policy(dir.path(), false);
    p.stop_phrase = "stop dictation".into();
    let job = session
        .start(p, engine, feed.clone(), None, Instant::now())
        .unwrap()
        .job_id;
    session.set_hands_free(&job);
    feed.speak(600);
    let transcript = session.stop().unwrap();
    assert_eq!(transcript.text, "", "the phrase alone leaves nothing");
    assert!(inserted(&rec).is_empty(), "nothing to insert");
}

#[test]
fn an_empty_stop_phrase_is_off() {
    let (dir, rec, session, engine, feed) = rig("Send it, stop dictation.");
    let job = session
        .start(
            policy(dir.path(), false),
            engine.clone(),
            feed.clone(),
            None,
            Instant::now(),
        )
        .unwrap()
        .job_id;
    session.set_hands_free(&job);
    feed.speak(1_000);
    quiet(&feed, 800);
    assert_eq!(engine.calls.load(Ordering::Relaxed), 0);
    session.stop().unwrap();
    assert_eq!(inserted(&rec), ["Send it, stop dictation."]);
}

#[test]
fn a_hands_free_parakeet_take_with_stop_phrase_skips_held_rounds() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use dettivo_engine_proto::{Backend, RecognizeResult};
    use dettivo_speech::{Capabilities, EngineError, PreloadSource, RecognizeRequest, SttEngine};

    struct ParakeetGpu(AtomicUsize);
    impl SttEngine for ParakeetGpu {
        fn provider(&self) -> &str {
            "parakeet"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                supports_timestamps: true,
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
            _: Duration,
        ) -> Result<RecognizeResult, EngineError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(RecognizeResult {
                text: "Keep talking".into(),
                language: request.language,
                segments: Vec::new(),
                duration_ms: request.pcm.len() as u64 * 1000 / 16_000,
                backend: Backend::Vulkan,
            })
        }
        fn cancel(&self) {}
        fn backend(&self) -> Option<Backend> {
            Some(Backend::Vulkan)
        }
    }

    let (dir, rec, session, _, feed) = rig("unused");
    let engine = Arc::new(ParakeetGpu(AtomicUsize::new(0)));
    let mut p = policy(dir.path(), false);
    p.stop_phrase = "stop dictation".into();
    let job = session
        .start(p, engine.clone(), feed.clone(), None, Instant::now())
        .unwrap()
        .job_id;
    assert!(session.set_hands_free(&job));
    // Continuous speech past one 1.5 s round cadence without a pause:
    // StopWatch stays idle and HeldRounds must not contend for the engine.
    feed.speak(1_800);
    std::thread::sleep(Duration::from_millis(1_700));
    assert_eq!(
        engine.0.load(Ordering::Relaxed),
        0,
        "HeldRounds must not decode during a hands-free take with stop_phrase"
    );
    let transcript = session.stop().unwrap();
    assert_eq!(transcript.text, "Keep talking");
    assert_eq!(inserted(&rec), ["Keep talking"]);
    assert_eq!(
        engine.0.load(Ordering::Relaxed),
        1,
        "only the whole-take release decode ran"
    );
}
