//! A dictation while a meeting records (ADR 0106), against the live
//! daemon with the mock microphone. With Parakeet dictating beside a
//! tiny.en meeting, the dictation runs and finishes while the meeting
//! keeps recording; a second dictation and a meeting start meanwhile are
//! refused with `sessionActive`; the always-ready microphone stays closed
//! through the dictation and reopens once the meeting's capture ended; no
//! cue plays; and under `exclude` the meeting's microphone take is silence
//! for the journaled span, while `keep` journals none. When the meeting
//! and the dictation would share the whisper engine, the start is refused
//! and the pill hears why. Skipped without tiny.en, jfk.wav or the local
//! Parakeet v2 model.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::meetings::{Subscriber, env, spawn, start_params, wait_status};
use common::{DAEMON, Daemon, Tree, local_model, tree_with_tiny, wait_for};
use serde_json::{Value, json};

const V2_MANIFEST: &str = r#"{"provider":"parakeet","id":"parakeet-v2","sha256":"2027e2e1a4dc60ccdd8558f93b15e7c0db4ef8895b4e82e889f3a6275d8119c6","size_bytes":903835936,"downloaded_at":0,"catalogue_version":1,"verified":true}"#;

const ENGINE: Duration = Duration::from_secs(120);

fn local_parakeet() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    let model = data.join("dettivo/models/parakeet/parakeet-v2/tdt-0.6b-v2-q8_0.gguf");
    model.is_file().then_some(model)
}

/// A tree with tiny.en as the meeting model and Parakeet v2 linked in
/// for dictation (selected once the daemon runs); `extra` is appended.
fn separate_engines(extra: &str) -> Option<(Tree, PathBuf)> {
    let (Some((tiny, wav)), Some(parakeet)) = (local_model(), local_parakeet()) else {
        eprintln!("skip: tiny.en, jfk.wav or parakeet-v2 missing");
        return None;
    };
    let tree = tree_with_tiny(
        &tiny,
        &format!(
            "[engines.parakeet]\nbackend = \"cpu\"\n[hotkeys]\nbackend = \"none\"\nsounds = true\n[audio]\nkeep_microphone_ready = true\n{extra}"
        ),
    );
    let config = tree.config_file();
    let text = std::fs::read_to_string(&config).unwrap().replace(
        "model = \"tiny.en\"\n",
        "model = \"tiny.en\"\nmeeting_model = \"tiny.en\"\nparakeet_model_id = \"parakeet-v2\"\n",
    );
    std::fs::write(&config, text).unwrap();
    let dir = tree.root().join("data/dettivo/models/parakeet/parakeet-v2");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&parakeet, dir.join(parakeet.file_name().unwrap())).unwrap();
    std::fs::write(dir.join("manifest.json"), V2_MANIFEST).unwrap();
    let bin_dir = Path::new(DAEMON).parent().unwrap();
    if !bin_dir.join("dettivo-engine-parakeet").is_file() {
        let status = std::process::Command::new(std::env::var("CARGO").unwrap_or("cargo".into()))
            .args(["build", "-q", "-p", "dettivo-engine-parakeet"])
            .status()
            .unwrap();
        assert!(status.success());
    }
    Some((tree, wav))
}

fn conflict_kind(resp: &Value) -> (&str, &str) {
    (
        resp["error"]["data"]["app_code"].as_str().unwrap_or("-"),
        resp["error"]["data"]["details"]["kind"]
            .as_str()
            .unwrap_or("-"),
    )
}

fn ring(daemon: &Daemon) -> Value {
    daemon.result("audio.devices", json!({}))["microphone_ready"].clone()
}

fn start_meeting(daemon: &Daemon) -> String {
    let started = daemon.result("meetings.start", start_params("Beside"));
    started["ref"]["id"].as_str().unwrap().to_string()
}

/// The journal's `dictation_excluded` spans as (start_ms, end_ms).
fn spans(dir: &Path) -> Vec<(u64, u64)> {
    let text = std::fs::read_to_string(dir.join("journal.jsonl")).unwrap_or_default();
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["event"] == "dictation_excluded")
        .map(|e| {
            let d = e["detail"].as_str().unwrap().to_string();
            let n = |k: &str| -> u64 {
                d.split_whitespace()
                    .find_map(|kv| kv.strip_prefix(k))
                    .unwrap()
                    .parse()
                    .unwrap()
            };
            (n("start_ms="), n("end_ms="))
        })
        .collect()
}

/// Runs one dictation of about `hold` while the meeting records and
/// checks the refusals meanwhile; answers the stop's job state.
fn dictate_beside(daemon: &Daemon, hold: Duration) -> String {
    daemon.result("dictation.start", json!({"language": "en", "mode": "raw"}));
    let second = daemon.request("dictation.start", json!({"language": "en", "mode": "raw"}));
    assert_eq!(
        conflict_kind(&second),
        ("CONFLICT", "sessionActive"),
        "{second}"
    );
    let meeting = daemon.request("meetings.start", start_params("Second"));
    assert_eq!(
        conflict_kind(&meeting),
        ("CONFLICT", "sessionActive"),
        "{meeting}"
    );
    std::thread::sleep(hold);
    let stopped = daemon.result_within("dictation.stop", json!({}), ENGINE);
    stopped["job"]["state"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn a_dictation_beside_a_meeting_runs_and_stays_out_of_the_meeting() {
    let Some((tree, wav)) = separate_engines("") else {
        return;
    };
    let daemon = spawn(tree, &env(&wav, &wav, &[]));
    daemon.result("speech.selection.set", json!({"provider": "parakeet"}));
    assert!(wait_for(Duration::from_secs(10), || ring(&daemon)["state"] == "open"));
    let id = start_meeting(&daemon);
    assert_eq!(ring(&daemon)["state"], "closed");

    std::thread::sleep(Duration::from_millis(1500));
    let job = dictate_beside(&daemon, Duration::from_millis(2500));
    assert_eq!(
        job, "succeeded",
        "the dictation finished beside the meeting"
    );
    let status = daemon.result("meetings.status", json!({"meeting_id": id}));
    assert_eq!(status["status"], "recording", "{status}");
    // ADR 0092: the ring stays closed after the dictation, for the meeting.
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(ring(&daemon)["state"], "closed", "{}", ring(&daemon));

    // The span settles once the holdback passed its end.
    let dir = daemon.tree.root().join("data/dettivo/meetings").join(&id);
    assert!(wait_for(Duration::from_secs(5), || spans(&dir).len() == 1));
    daemon.result("meetings.stop", json!({"meeting_id": id}));
    wait_status(&daemon, &id, "completed");
    assert!(wait_for(Duration::from_secs(10), || ring(&daemon)["state"] == "open"));

    let (start, end) = spans(&dir)[0];
    assert!(
        end - start >= 2500,
        "the span covers the hold: {start}..{end}"
    );
    let sidecar: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("takes.json")).unwrap()).unwrap();
    let offset = sidecar["takes"][0]["start_offset_ms"].as_u64().unwrap();
    let mic: Vec<i16> = hound::WavReader::open(dir.join("microphone.wav"))
        .unwrap()
        .samples::<i16>()
        .map(Result::unwrap)
        .collect();
    // A chunk's stamp may trail its place in the take by one chunk.
    let at = |ms: u64| ((ms - offset) * 16) as usize;
    let inside = &mic[at(start + 100)..at(end - 100).min(mic.len())];
    assert!(!inside.is_empty() && inside.iter().all(|&s| s == 0));
    assert!(
        mic[..at(start - 100)].iter().any(|&s| s != 0),
        "speech before"
    );
    let metadata: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("metadata.json")).unwrap()).unwrap();
    assert_eq!(metadata["dictation_spans"][0]["start_ms"], start);

    let sounds = std::fs::read_to_string(daemon.tree.root().join("state/dettivo/qa/sounds.txt"))
        .unwrap_or_default();
    assert_eq!(sounds, "", "no cue while the meeting captured");
    daemon.stop();
}

#[test]
fn keep_leaves_the_dictation_in_the_meeting() {
    let Some((tree, wav)) = separate_engines("[meetings]\ndictation_overlap = \"keep\"\n") else {
        return;
    };
    let daemon = spawn(tree, &env(&wav, &wav, &[]));
    daemon.result("speech.selection.set", json!({"provider": "parakeet"}));
    let id = start_meeting(&daemon);
    std::thread::sleep(Duration::from_millis(500));
    dictate_beside(&daemon, Duration::from_millis(1000));
    std::thread::sleep(Duration::from_millis(1500));
    let dir = daemon.tree.root().join("data/dettivo/meetings").join(&id);
    assert!(spans(&dir).is_empty());
    daemon.result("meetings.cancel", json!({"meeting_id": id}));
    daemon.stop();
}

#[test]
fn a_dictation_on_the_meetings_engine_is_refused_and_the_pill_hears_why() {
    let Some((tiny, wav)) = local_model() else {
        eprintln!("skip: tiny.en or jfk.wav missing");
        return;
    };
    let daemon = spawn(tree_with_tiny(&tiny, ""), &env(&wav, &wav, &[]));
    let id = start_meeting(&daemon);
    let mut events = Subscriber::open(&daemon, &["dictation.state"]);
    let refused = daemon.request("dictation.start", json!({"language": "en", "mode": "raw"}));
    assert_eq!(
        conflict_kind(&refused),
        ("CONFLICT", "sessionActive"),
        "{refused}"
    );
    let seen = events.collect(|p| p["payload"]["state"] == "idle", Duration::from_secs(5));
    let failed = seen
        .iter()
        .find(|p| p["payload"]["state"] == "failed")
        .unwrap_or_else(|| panic!("no failed notice: {seen:?}"));
    let reason = failed["payload"]["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("the meeting") && reason.contains("whisper"),
        "{reason}"
    );
    assert_eq!(
        daemon.result("dictation.status", json!({}))["is_active"],
        false
    );
    daemon.result("meetings.cancel", json!({"meeting_id": id}));
    daemon.stop();
}
