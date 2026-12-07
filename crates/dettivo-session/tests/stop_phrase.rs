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
