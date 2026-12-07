//! A dictation beside a meeting: under `exclude` the microphone take is
//! silence for exactly the span by capture time, its end widened by the
//! stamp margin, and the span is
//! journaled and listed in `metadata.json`, while the system take keeps
//! every sample; a tap's span silences nothing; under `keep` the link
//! marks nothing and the microphone take keeps every sample.

mod common;

use std::time::{Duration, Instant};

use common::{FakeEngine, Feeds, policy, setup, tone};
use dettivo_audio::Event;
use dettivo_meeting::{METADATA_FILE, Policy, overlap};
use dettivo_storage::meetings::MeetingRow;

fn samples(path: &std::path::Path) -> Vec<i16> {
    hound::WavReader::open(path)
        .unwrap()
        .samples::<i16>()
        .map(Result::unwrap)
        .collect()
}

/// Feeds 2 s of tone in 100 ms chunks on both tracks, chunk k's last
/// sample captured at `origin + (k + 1) * 100 ms`, then lets the worker
/// drain them.
fn feed(feeds: &Feeds, origin: Instant) {
    for k in 0..20u64 {
        let at = origin + Duration::from_millis((k + 1) * 100);
        let pcm = tone(100, 3000);
        feeds
            .mic(0)
            .send(Event::Pcm {
                pcm: pcm.clone(),
                at,
            })
            .unwrap();
        feeds.system().send(Event::Pcm { pcm, at }).unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn exclude_silences_the_span_on_the_microphone_alone_and_records_it() {
    let (session, _log, _rows, feeds, _dir) = setup(Feeds::new(false, false));
    let row = MeetingRow::new();
    let id = row.id.clone();
    let policy = Policy {
        exclude_dictation: true,
        live: false,
        ..policy()
    };
    session
        .start(policy, feeds.clone(), FakeEngine::new(Duration::ZERO), row)
        .unwrap();
    let link = session.dictation_link();
    assert!(link.capturing());
    let origin = Instant::now();
    // A tap marks a span and forgets it: nothing of it is silenced.
    assert!(link.began(origin + ms(100)));
    link.discarded();
    assert!(link.began(origin + ms(500)));
    link.committed(origin + ms(500));
    link.ended(origin + ms(1000));
    feed(&feeds, origin);
    session.stop().unwrap();
    assert!(session.wait_idle(Duration::from_secs(10)));
    assert!(!link.capturing());

    let dir = session.artifacts().dir(&id);
    let mic = samples(&dir.join("microphone.wav"));
    assert_eq!(mic.len(), 32_000, "no sample dropped");
    let silent: Vec<usize> = (0..mic.len()).filter(|&i| mic[i] == 0).collect();
    // Sample i was captured at origin + (i + 1) / 16 ms.
    assert_eq!(silent.first(), Some(&7_999), "from the sample at 500 ms");
    assert_eq!(
        silent.last(),
        Some(&16_798),
        "to the last before 1000 + 50 ms"
    );
    assert_eq!(silent.len(), 8_800);
    let system = samples(&dir.join("system.wav"));
    assert!(system.len() == 32_000 && system.iter().all(|&s| s != 0));

    assert_eq!(overlap::excluded_spans(&dir), [(500, 1050)]);
    let metadata: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(METADATA_FILE)).unwrap()).unwrap();
    assert_eq!(
        metadata["dictation_spans"],
        serde_json::json!([{"start_ms": 500, "end_ms": 1050}])
    );
}

#[test]
fn a_span_open_when_the_meeting_stops_ends_with_the_capture() {
    let (session, _log, _rows, feeds, _dir) = setup(Feeds::new(false, false));
    let row = MeetingRow::new();
    let id = row.id.clone();
    let policy = Policy {
        exclude_dictation: true,
        live: false,
        ..policy()
    };
    session
        .start(policy, feeds.clone(), FakeEngine::new(Duration::ZERO), row)
        .unwrap();
    let origin = Instant::now();
    assert!(session.dictation_link().began(origin + ms(1500)));
    session.dictation_link().committed(origin);
    feed(&feeds, origin);
    session.stop().unwrap();
    assert!(session.wait_idle(Duration::from_secs(10)));
    let dir = session.artifacts().dir(&id);
    let mic = samples(&dir.join("microphone.wav"));
    assert!(mic[..23_999].iter().all(|&s| s != 0));
    assert!(mic[23_999..].iter().all(|&s| s == 0));
    let spans = overlap::excluded_spans(&dir);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].0, 1500);
}

#[test]
fn keep_marks_nothing_and_the_microphone_keeps_every_sample() {
    let (session, _log, _rows, feeds, _dir) = setup(Feeds::new(false, false));
    let row = MeetingRow::new();
    let id = row.id.clone();
    let policy = Policy {
        live: false,
        ..policy()
    };
    session
        .start(policy, feeds.clone(), FakeEngine::new(Duration::ZERO), row)
        .unwrap();
    let link = session.dictation_link();
    let origin = Instant::now();
    assert!(link.capturing());
    assert!(!link.began(origin + ms(500)), "keep marks no span");
    link.ended(origin + ms(1000));
    feed(&feeds, origin);
    session.stop().unwrap();
    assert!(session.wait_idle(Duration::from_secs(10)));
    let dir = session.artifacts().dir(&id);
    let mic = samples(&dir.join("microphone.wav"));
    assert!(mic.len() == 32_000 && mic.iter().all(|&s| s != 0));
    assert!(overlap::excluded_spans(&dir).is_empty());
}
