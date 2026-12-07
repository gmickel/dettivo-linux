//! Daemon integration tests for `transcripts.transcribe` (Linux addition):
//! refuses missing models, bad formats, and unknown uploads, and transcribes a
//! committed audio upload with `save = false` (leaving History untouched) and
//! `save = true` (recording a completed History item).

mod common;

use std::time::Duration;

use base64::Engine as _;
use common::{Daemon, Tree, local_model, tree_with_tiny};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Cold Whisper load under `DETTIVO_FORCE_CPU` on a busy runner can outrun the
/// 30-second default socket read window.
const ENGINE: Duration = Duration::from_secs(120);

fn upload(daemon: &Daemon, content_type: &str, bytes: &[u8]) -> String {
    let begun = daemon.result(
        "transfer.begin",
        json!({"direction": "upload", "content_type": content_type, "size_hint": bytes.len()}),
    );
    let id = begun["transfer_id"].as_str().unwrap().to_string();
    let mut total = 0;
    for (i, chunk) in bytes.chunks(256 * 1024).enumerate() {
        daemon.result(
            "transfer.chunk",
            json!({
                "transfer_id": id,
                "seq": i + 1,
                "data_b64": base64::engine::general_purpose::STANDARD.encode(chunk),
            }),
        );
        total += 1;
    }
    daemon.result(
        "transfer.commit",
        json!({
            "transfer_id": id,
            "total_chunks": total,
            "sha256": format!("{:x}", Sha256::digest(bytes)),
        }),
    );
    id
}

#[test]
fn transcribe_rejects_missing_model_and_transcribes_committed_upload() {
    let missing_daemon = Daemon::spawn(Tree::new(), &[]);
    let missing = missing_daemon.request(
        "transcripts.transcribe",
        json!({
            "transfer_id": "xfer_none",
            "filename": "clip.wav",
            "format": "txt",
            "language": "en",
            "mode": "raw",
            "save": false,
        }),
    );
    assert_eq!(
        missing["error"]["data"]["app_code"], "NOT_FOUND",
        "{missing}"
    );
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("not downloaded"),
        "{missing}"
    );
    missing_daemon.stop();

    let Some((model, wav)) = local_model() else {
        return;
    };
    let daemon = Daemon::spawn(
        tree_with_tiny(&model, ""),
        &[("DETTIVO_QA_MODE", "1"), ("DETTIVO_FORCE_CPU", "1")],
    );

    let bad_format = daemon.request(
        "transcripts.transcribe",
        json!({
            "transfer_id": "xfer_none",
            "filename": "clip.wav",
            "format": "docx",
            "language": "en",
            "mode": "raw",
            "save": false,
        }),
    );
    assert_eq!(
        bad_format["error"]["data"]["app_code"], "INVALID_PARAMS",
        "{bad_format}"
    );

    let missing_upload = daemon.request(
        "transcripts.transcribe",
        json!({
            "transfer_id": "xfer_missing",
            "filename": "clip.wav",
            "format": "txt",
            "language": "en",
            "mode": "raw",
            "save": false,
        }),
    );
    assert_eq!(
        missing_upload["error"]["data"]["app_code"], "NOT_FOUND",
        "{missing_upload}"
    );
    assert!(
        missing_upload["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Transfer not found"),
        "{missing_upload}"
    );

    let bytes = std::fs::read(&wav).unwrap();
    let list_params = json!({"kinds": ["dictation", "meeting"], "limit": 10, "cursor": null});
    let before = daemon.result("transcripts.list", list_params.clone())["items"]
        .as_array()
        .unwrap()
        .len();

    let xfer_unsaved = upload(&daemon, "audio/wav", &bytes);
    let unsaved = daemon.result_within(
        "transcripts.transcribe",
        json!({
            "transfer_id": xfer_unsaved,
            "filename": "jfk.wav",
            "format": "txt",
            "language": "en",
            "mode": "raw",
            "save": false,
        }),
        ENGINE,
    );
    let text = unsaved["text"].as_str().unwrap().to_lowercase();
    assert!(
        text.contains("country") || text.contains("americans"),
        "{unsaved}"
    );
    assert!(unsaved["ref"].is_null(), "{unsaved}");
    let after_unsaved = daemon.result("transcripts.list", list_params)["items"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(after_unsaved, before);

    let xfer_saved = upload(&daemon, "audio/wav", &bytes);
    let saved = daemon.result_within(
        "transcripts.transcribe",
        json!({
            "transfer_id": xfer_saved,
            "filename": "jfk.wav",
            "format": "json",
            "language": "en",
            "mode": "raw",
            "save": true,
        }),
        ENGINE,
    );
    assert_eq!(saved["ref"]["kind"], "dictation", "{saved}");
    assert!(!saved["segments"].as_array().unwrap().is_empty(), "{saved}");
    let stored = daemon.result("transcripts.get", json!({"ref": saved["ref"]}));
    assert_eq!(stored["facts"]["status"], "completed", "{stored}");
    daemon.stop();
}
