//! Live-daemon integration tests for automatic call detection RPCs:
//! `meetings.auto.status`, `meetings.dismiss`, and `system.diagnostics`
//! (`meetings.auto.status` probe).

mod common;

use common::{Daemon, Tree};
use serde_json::json;

#[test]
fn auto_status_reports_defaults_disclosure_gate_and_dismiss_roundtrip() {
    let tree = Tree::new();
    tree.write_config("[meetings.auto]\nmode = \"auto\"\nend_grace_seconds = 45\n");
    let daemon = Daemon::spawn(
        tree,
        &[
            ("DETTIVO_QA_MODE", "1"),
            ("DETTIVO_E2E_DISCLOSURE", "pending"),
        ],
    );

    // Without disclosure acknowledged, `auto` downgrades effective_mode to `offer`.
    let status = daemon.result("meetings.auto.status", json!({}));
    assert_eq!(status["mode"], "auto");
    assert_eq!(status["effective_mode"], "offer");
    assert_eq!(status["disclosure_acknowledged"], false);
    assert_eq!(status["end_grace_seconds"], 45);
    assert!(status.get("active_offer").is_none());

    // Dismissing an unknown offer id succeeds cleanly with dismissed = false.
    let dismissed = daemon.result("meetings.dismiss", json!({ "offer_id": "offer_999" }));
    assert_eq!(dismissed["offer_id"], "offer_999");
    assert_eq!(dismissed["dismissed"], false);

    // `system.diagnostics` exposes `meetings.auto.status` for `dettivo doctor`.
    let diag = daemon.result("system.diagnostics", json!({}));
    let probe = &diag["probes"]["meetings.auto.status"];
    assert_eq!(probe["state"], "success");
    assert_eq!(probe["result"]["mode"], "auto");
    assert_eq!(probe["result"]["effective_mode"], "offer");

    // Once disclosure is acknowledged, effective_mode unlocks to `auto`.
    daemon.result("meetings.disclosure.acknowledge", json!({}));
    let status_after = daemon.result("meetings.auto.status", json!({}));
    assert_eq!(status_after["disclosure_acknowledged"], true);
    assert_eq!(status_after["effective_mode"], "auto");
}
