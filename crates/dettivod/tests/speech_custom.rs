//! Custom models, cache discovery and mirrors against a live daemon:
//! `speech.models.add` registers a local file after a header check,
//! status tags it `source = "custom"`, the selection takes it, deletion
//! removes it and it survives a restart; `speech.models.discover` takes a
//! catalogue model out of the Hugging Face cache only on a checksum
//! match; and a mirror serves the Hugging Face sources under the same
//! checksum, `[models] mirror_url` before `HF_ENDPOINT`.

mod common;

use std::time::Duration;

use common::{Daemon, Tree};
use dettivo_proto::methods::speech::{ModelDeleteResult, ModelsStatusResult, ProvidersListResult};
use dettivo_proto::methods::speech_models::{DiscoverResult, ModelAddResult};
use dettivo_speech::fixture_server::FixtureServer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const WEIGHTS: &[u8] = b"lmgg\x98\xca\x00\x00 the catalogue's test weights";

/// A tree whose catalogue lists `whisper/test` (the selection) at `url`
/// with the checksum of `WEIGHTS`; `extra` joins `[models]`.
fn tree(url: &str, extra: &str) -> Tree {
    let tree = Tree::new();
    let sha = format!("{:x}", Sha256::digest(WEIGHTS));
    let catalogue = format!(
        r#"version = 3

[[models]]
provider = "whisper"
id = "test"
display_name = "Test"
kind = "stt"
file_name = "ggml-test.bin"
size_bytes = {}
url = "{url}"
sha256 = "{sha}"
license = "MIT"
redistribution = "test fixture"
languages = ["en"]
default = true
"#,
        WEIGHTS.len()
    );
    let path = tree.root().join("catalogue.toml");
    std::fs::write(&path, catalogue).unwrap();
    tree.write_config(&format!(
        "[engines]\ndirectory = \"/nonexistent\"\n[speech]\nmodel = \"test\"\n[models]\nverify_on_start = false\ncatalogue_file = \"{}\"\n{extra}",
        path.display()
    ));
    tree
}

fn rows(daemon: &Daemon) -> ModelsStatusResult {
    serde_json::from_value(daemon.result("speech.models.status", json!({}))).unwrap()
}

fn error_of(reply: &Value) -> (String, String) {
    (
        reply["error"]["data"]["app_code"]
            .as_str()
            .unwrap_or("")
            .into(),
        reply["error"]["message"].as_str().unwrap_or("").into(),
    )
}

#[test]
fn a_local_file_is_added_selected_kept_across_a_restart_and_deleted() {
    let tree = tree("https://huggingface.co/x/ggml-test.bin", "");
    let file = tree.root().join("my-model.bin");
    std::fs::write(&file, b"lmgg\x01\x00\x00\x00 custom weights").unwrap();
    let zip = tree.root().join("archive.bin");
    std::fs::write(&zip, b"PK\x03\x04 not a model").unwrap();
    let models_dir = tree.root().join("data/dettivo/models");
    let daemon = Daemon::spawn(tree, &[]);

    let refused = daemon.request(
        "speech.models.add",
        json!({"provider": "whisper", "path": zip.to_string_lossy()}),
    );
    let (code, message) = error_of(&refused);
    assert_eq!(code, "INVALID_PARAMS", "{refused}");
    assert!(
        message.contains("is not a whisper.cpp ggml model"),
        "{message}"
    );
    let refused = daemon.request(
        "speech.models.add",
        json!({"provider": "whisper", "path": file.to_string_lossy(), "id": "test"}),
    );
    assert!(
        error_of(&refused).1.contains("is a catalogue model"),
        "{refused}"
    );

    let added: ModelAddResult = serde_json::from_value(daemon.result(
        "speech.models.add",
        json!({"provider": "whisper", "path": file.to_string_lossy(), "id": "mine", "display_name": "Mine"}),
    ))
    .unwrap();
    assert!(added.linked);
    let row = &added.model;
    assert_eq!(row.source.as_deref(), Some("custom"));
    assert_eq!(serde_json::to_value(row.readiness).unwrap(), "ready");
    assert_eq!(row.display_name, "Mine");
    let placed = models_dir.join("custom/whisper/mine/mine.bin");
    assert_eq!(row.path.as_deref(), Some(placed.to_string_lossy().as_ref()));

    let status = rows(&daemon);
    let catalogue_row = status.models.iter().find(|m| m.id == "test").unwrap();
    assert_eq!(catalogue_row.source, None, "catalogue rows carry no source");
    assert!(status.models.iter().any(|m| m.id == "mine"));
    let download = daemon.request(
        "speech.models.download",
        json!({"provider": "whisper", "model": "mine"}),
    );
    assert!(
        error_of(&download).1.contains("never downloaded"),
        "{download}"
    );

    daemon.result("speech.selection.set", json!({"model": "mine"}));
    let providers: ProvidersListResult =
        serde_json::from_value(daemon.result("speech.providers.list", json!({}))).unwrap();
    let whisper = providers
        .providers
        .iter()
        .find(|p| p.id == "whisper")
        .unwrap();
    assert!(
        whisper
            .models
            .iter()
            .any(|m| m.id == "mine" && m.is_downloaded)
    );

    // The registration is files: a restarted daemon lists it again.
    let (_log, tree) = daemon.stop_keep();
    let config = std::fs::read_to_string(tree.config_file()).unwrap();
    assert!(config.contains("model = \"mine\""), "{config}");
    let daemon = Daemon::spawn(tree, &[]);
    let mine = rows(&daemon)
        .models
        .into_iter()
        .find(|m| m.id == "mine")
        .unwrap();
    assert!(mine.is_selected);
    assert_eq!(serde_json::to_value(mine.readiness).unwrap(), "ready");

    let conflict = daemon.request(
        "speech.models.delete",
        json!({"provider": "whisper", "model": "mine"}),
    );
    assert_eq!(error_of(&conflict).0, "CONFLICT", "{conflict}");
    let deleted: ModelDeleteResult = serde_json::from_value(daemon.result(
        "speech.models.delete",
        json!({"provider": "whisper", "model": "mine", "force": true}),
    ))
    .unwrap();
    assert!(deleted.deleted);
    assert_eq!(
        serde_json::to_value(deleted.model.readiness).unwrap(),
        "missing"
    );
    assert!(!models_dir.join("custom/whisper/mine").exists());
    assert!(file.is_file(), "the source file stays");
    assert!(!rows(&daemon).models.iter().any(|m| m.id == "mine"));
    daemon.stop();
}

#[test]
fn discovery_takes_a_catalogue_model_from_the_cache_only_on_a_checksum_match() {
    let tree = tree("https://huggingface.co/x/ggml-test.bin", "");
    // The default hub under XDG_CACHE_HOME, as a test daemon sets it.
    let repo = tree.root().join("cache/huggingface/hub/models--x--y");
    std::fs::create_dir_all(repo.join("blobs")).unwrap();
    std::fs::create_dir_all(repo.join("snapshots/r")).unwrap();
    let mut decoy = WEIGHTS.to_vec();
    decoy[10] ^= 1;
    std::fs::write(repo.join("blobs/a"), &decoy).unwrap();
    std::fs::write(repo.join("blobs/b"), WEIGHTS).unwrap();
    std::os::unix::fs::symlink("../../blobs/b", repo.join("snapshots/r/ggml-test.bin")).unwrap();
    let hub = tree.root().join("cache/huggingface/hub");
    let daemon = Daemon::spawn(tree, &[]);

    let dry: DiscoverResult =
        serde_json::from_value(daemon.result("speech.models.discover", json!({}))).unwrap();
    assert_eq!(dry.hub_dir.as_deref(), Some(hub.to_string_lossy().as_ref()));
    assert_eq!(dry.models.len(), 1, "{dry:?}");
    assert_eq!(dry.models[0].model, "test");
    assert!(dry.models[0].source.ends_with("blobs/b"), "{dry:?}");
    assert_eq!(serde_json::to_value(dry.models[0].state).unwrap(), "found");
    let test = rows(&daemon)
        .models
        .into_iter()
        .find(|m| m.id == "test")
        .unwrap();
    assert_eq!(serde_json::to_value(test.readiness).unwrap(), "missing");

    let applied: DiscoverResult =
        serde_json::from_value(daemon.result("speech.models.discover", json!({"apply": true})))
            .unwrap();
    assert_eq!(
        serde_json::to_value(applied.models[0].state).unwrap(),
        "linked"
    );
    let test = rows(&daemon)
        .models
        .into_iter()
        .find(|m| m.id == "test")
        .unwrap();
    assert_eq!(serde_json::to_value(test.readiness).unwrap(), "ready");
    let again: DiscoverResult =
        serde_json::from_value(daemon.result("speech.models.discover", json!({}))).unwrap();
    assert!(again.models.is_empty(), "a ready model is not looked for");
    daemon.stop();
}

fn download_ready(daemon: &Daemon) -> bool {
    daemon.result(
        "speech.models.download",
        json!({"provider": "whisper", "model": "test"}),
    );
    common::wait_for(Duration::from_secs(10), || {
        let test = rows(daemon)
            .models
            .into_iter()
            .find(|m| m.id == "test")
            .unwrap();
        serde_json::to_value(test.readiness).unwrap() != "downloading"
    });
    let test = rows(daemon)
        .models
        .into_iter()
        .find(|m| m.id == "test")
        .unwrap();
    serde_json::to_value(test.readiness).unwrap() == "ready"
}

#[test]
fn a_mirror_serves_the_huggingface_sources_and_the_config_wins_over_the_environment() {
    let served = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(served.path().join("x")).unwrap();
    std::fs::write(served.path().join("x/ggml-test.bin"), WEIGHTS).unwrap();
    let server = FixtureServer::serve(served.path().to_path_buf());
    let origin = "https://huggingface.co/x/ggml-test.bin";

    // HF_ENDPOINT alone points downloads at the mirror.
    let daemon = Daemon::spawn(tree(origin, ""), &[("HF_ENDPOINT", &server.url)]);
    assert!(download_ready(&daemon));
    assert_eq!(server.seen().last().unwrap().path, "/x/ggml-test.bin");
    daemon.stop();

    // The configured mirror wins over a dead HF_ENDPOINT.
    let extra = format!("mirror_url = \"{}/\"\n", server.url);
    let before = server.seen().len();
    let daemon = Daemon::spawn(
        tree(origin, &extra),
        &[("HF_ENDPOINT", "http://127.0.0.1:1")],
    );
    assert!(download_ready(&daemon));
    assert_eq!(server.seen().len(), before + 1);
    daemon.stop();

    // A mirror that serves other bytes is quarantined, never ready.
    server
        .behaviour
        .corrupt
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let daemon = Daemon::spawn(tree(origin, &extra), &[]);
    assert!(!download_ready(&daemon));
    let test = rows(&daemon)
        .models
        .into_iter()
        .find(|m| m.id == "test")
        .unwrap();
    assert_eq!(serde_json::to_value(test.readiness).unwrap(), "quarantined");
    daemon.stop();
}
