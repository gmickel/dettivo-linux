//! `[insert] submit_apps` against the live daemon (ADR 0107): a take typed
//! into a listed app is followed by a Return once `submit_delay_ms` passed,
//! and `dictation.cancel` meanwhile keeps the text, drops the Return and
//! answers with the take's job. With nothing waiting, a cancel is
//! `NOT_FOUND` as before.

mod common;

use std::time::Duration;

use common::{Daemon, local_model, tree_with_tiny};
use serde_json::json;

fn take(daemon: &Daemon) -> String {
    let started = daemon.result("dictation.toggle", json!({}));
    let job = started["job"]["job_id"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(1500));
    let stopped = daemon.result("dictation.toggle", json!({}));
    assert_eq!(stopped["insertion"]["outcome"], "inserted", "{stopped}");
    job
}

#[test]
fn a_take_into_a_submit_app_gets_a_return_unless_cancelled() {
    let Some((model, wav)) = local_model() else {
        eprintln!("skip: tiny.en or jfk.wav missing (run scripts/models/fetch-test-model.sh)");
        return;
    };
    let tree = tree_with_tiny(
        &model,
        "join_continuations = false\n[hotkeys]\nbackend = \"none\"\n[insert]\nsubmit_apps = [\"org.gnome.*\"]\nsubmit_delay_ms = 1500\n",
    );
    let daemon = Daemon::spawn(
        tree,
        &[
            ("DETTIVO_QA_MODE", "1"),
            ("DETTIVO_MOCK_MIC", wav.to_str().unwrap()),
            ("DETTIVO_MOCK_INSERT", "1"),
        ],
    );
    let inserted = daemon.tree.root().join("state/dettivo/qa/inserted.txt");
    let lines = || {
        std::fs::read_to_string(&inserted)
            .unwrap_or_default()
            .split('\n')
            .map(str::to_string)
            .collect::<Vec<_>>()
    };

    // Cancelled inside the delay: the text stays and no Return follows.
    let job = take(&daemon);
    let cancelled = daemon.result("dictation.cancel", json!({}));
    assert_eq!(cancelled["job"]["job_id"], job.as_str());
    assert_eq!(cancelled["job"]["state"], "succeeded");
    assert_eq!(cancelled["job"]["message"], "submit cancelled");
    std::thread::sleep(Duration::from_millis(2000));
    let after_cancel = lines();
    assert_eq!(
        after_cancel.len(),
        2,
        "one line and no Return: {after_cancel:?}"
    );
    assert!(!after_cancel[0].is_empty());

    // Nothing waits any more: a cancel finds nothing, as before.
    let none = daemon.request("dictation.cancel", json!({}));
    assert_eq!(none["error"]["data"]["app_code"], "NOT_FOUND", "{none}");

    // Left alone, the Return follows the text.
    take(&daemon);
    std::thread::sleep(Duration::from_millis(2500));
    let after_submit = lines();
    // The mock writes "\n" plus its own line end: two empty lines.
    assert_eq!(after_submit.len(), 5, "{after_submit:?}");
    assert!(!after_submit[1].is_empty(), "the second take's text");
    assert_eq!(after_submit[2..], ["", "", ""], "then the Return");
    daemon.stop();
}
