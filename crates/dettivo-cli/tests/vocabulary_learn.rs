//! `dettivo vocabulary learn` end to end against a daemon in a temporary
//! tree (ADR 0108): a correction adds the term with the heard spelling, or
//! gives a term the file holds the spelling in place beside its comment;
//! teaching it again writes nothing; a spelling past the limit and a
//! correction that names the term itself write nothing; and the daemon
//! holds the change at once, so the next take hears it.

mod common;

use common::{Daemon, Tree, stderr, stdout};
use serde_json::{Value, json};

const FILE: &str = concat!(
    "[dictation]\n",
    "vocabulary = [\n",
    "  \"Dettivo\", # the product\n",
    "  { term = \"Clef\", sounds_like = [\"clay\"] }, # the app\n",
    "]\n",
);

fn daemon_with(config: &str) -> Daemon {
    let tree = Tree::new();
    tree.write_config(config);
    Daemon::spawn(tree, &[])
}

fn file(d: &Daemon) -> String {
    std::fs::read_to_string(d.tree.config_file()).unwrap()
}

fn vocabulary(d: &Daemon) -> Value {
    let out = d.cli(&["--json", "config", "get", "dictation.vocabulary"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let got: Value = serde_json::from_str(&stdout(&out)).unwrap();
    got["entries"][0]["value"].clone()
}

fn learn(d: &Daemon, heard: &str, term: &str) -> std::process::Output {
    d.cli(&["vocabulary", "learn", "--heard", heard, "--term", term])
}

#[test]
fn a_correction_teaches_the_vocabulary_once_and_keeps_the_file() {
    let d = daemon_with(FILE);

    let out = learn(&d, "sapient x t", "SapienXT");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        "added SapienXT to dictation.vocabulary; it sounds like sapient x t\n"
    );

    let out = learn(&d, "cleff", "clef");
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out), "clef now also sounds like cleff\n");
    let taught = concat!(
        "[dictation]\n",
        "vocabulary = [\n",
        "  \"Dettivo\", # the product\n",
        "  { term = \"Clef\", sounds_like = [\"clay\", \"cleff\"] }, # the app\n",
        "  { term = \"SapienXT\", sounds_like = [\"sapient x t\"] },\n",
        "]\n",
    );
    assert_eq!(file(&d), taught);
    assert_eq!(
        vocabulary(&d),
        json!([
            "Dettivo",
            {"term": "Clef", "sounds_like": ["clay", "cleff"]},
            {"term": "SapienXT", "sounds_like": ["sapient x t"]},
        ]),
        "the daemon holds the change for the next take"
    );

    let again = learn(&d, "Cleff", "Clef");
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert_eq!(
        stdout(&again),
        "Clef already sounds like Cleff; nothing written\n"
    );
    assert_eq!(file(&d), taught);

    let itself = learn(&d, "clef", "Clef");
    assert_eq!(itself.status.code(), Some(4), "invalid arguments");
    assert!(
        stderr(&itself).contains("nothing to teach"),
        "{}",
        stderr(&itself)
    );
    assert_eq!(file(&d), taught);
}

#[test]
fn a_spelling_past_the_limit_writes_nothing() {
    let full: Vec<String> = (0..16).map(|i| format!("\"s{i}\"")).collect();
    let config = format!(
        "[dictation]\nvocabulary = [{{ term = \"Clef\", sounds_like = [{}] }}]\n",
        full.join(", ")
    );
    let d = daemon_with(&config);
    let out = learn(&d, "clay", "Clef");
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("nothing was written") && stderr(&out).contains("at most 16"),
        "{}",
        stderr(&out)
    );
    assert_eq!(file(&d), config);
}
