//! End-to-end tests for `dettivo audio devices` and `dettivo audio set`.

mod common;

use common::{Daemon, Tree, stderr, stdout};
use serde_json::Value;

#[test]
fn audio_devices_and_set_round_trip() {
    let d = Daemon::spawn(Tree::new(), &[("PIPEWIRE_RUNTIME_DIR", "/nonexistent")]);

    let json_out = d.cli(&["--json", "audio", "devices"]);
    assert_eq!(json_out.status.code(), Some(0), "{}", stderr(&json_out));
    let payload: Value = serde_json::from_str(&stdout(&json_out)).unwrap();
    assert_eq!(payload["pipewire"], false);
    assert_eq!(payload["pinned"], "");
    assert!(payload["devices"].is_array());

    let human = d.cli(&["audio", "devices"]);
    assert_eq!(human.status.code(), Some(0), "{}", stderr(&human));
    assert_eq!(stdout(&human), "PipeWire: unavailable\n");

    let pin = d.cli(&["--json", "audio", "set", "alsa_input.usb_test"]);
    assert_eq!(pin.status.code(), Some(0), "{}", stderr(&pin));
    let pinned_entry: Value = serde_json::from_str(&stdout(&pin)).unwrap();
    assert_eq!(pinned_entry["key"], "audio.input_device");
    assert_eq!(pinned_entry["value"], "alsa_input.usb_test");

    let human_pinned = d.cli(&["audio", "devices"]);
    assert_eq!(
        human_pinned.status.code(),
        Some(0),
        "{}",
        stderr(&human_pinned)
    );
    assert_eq!(
        stdout(&human_pinned),
        "PipeWire: unavailable\nPinned: alsa_input.usb_test\n"
    );

    let reset = d.cli(&["--json", "audio", "set", "DEFAULT"]);
    assert_eq!(reset.status.code(), Some(0), "{}", stderr(&reset));
    let reset_entry: Value = serde_json::from_str(&stdout(&reset)).unwrap();
    assert_eq!(reset_entry["key"], "audio.input_device");
    assert_eq!(reset_entry["value"], "");

    let after = d.cli(&["--json", "audio", "devices"]);
    assert_eq!(after.status.code(), Some(0), "{}", stderr(&after));
    let after_payload: Value = serde_json::from_str(&stdout(&after)).unwrap();
    assert_eq!(after_payload["pinned"], "");
}
