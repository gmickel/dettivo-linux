use super::human;
use crate::doctor::models_facts;
use serde_json::json;

fn voice_gate_row(readiness: &str) -> String {
    let status = json!({ "models": [
        { "provider": "whisper", "id": "silero-vad", "readiness": readiness },
    ]});
    let report = json!({ "models": models_facts(&status) });
    human(&report)
        .lines()
        .find(|l| l.starts_with("voice gate"))
        .expect("a voice gate row")
        .to_string()
}

/// fn-79 R3: only an absent or refused model asks for a download; a model
/// on disk that start-up has not hashed yet says it is being checked.
#[test]
fn the_voice_gate_row_asks_for_a_download_only_when_the_model_is_absent() {
    let fetch = "run `dettivo speech download --model silero-vad`";
    for readiness in ["missing", "partial", "quarantined"] {
        let row = voice_gate_row(readiness);
        assert!(row.contains(fetch), "{readiness}: {row}");
        assert!(row.contains("gates on level alone"), "{readiness}: {row}");
    }
    assert_eq!(
        voice_gate_row("unverified"),
        "voice gate whisper/silero-vad unverified: on disk, checked before the voice gate first uses it"
    );
    assert_eq!(
        voice_gate_row("ready"),
        "voice gate whisper/silero-vad ready"
    );
    assert_eq!(
        voice_gate_row("downloading"),
        "voice gate whisper/silero-vad downloading"
    );
}

/// fn-81 R6: an always-ready microphone that cannot open is a doctor
/// row naming the failure.
#[test]
fn the_microphone_ready_row_names_its_state() {
    let row_on = |pipewire: bool, ready: serde_json::Value| {
        human(&json!({ "audio": { "pipewire": pipewire, "microphone_ready": ready } }))
            .lines()
            .find(|l| l.starts_with("microphone ready"))
            .expect("a microphone ready row")
            .to_string()
    };
    let row = |ready: serde_json::Value| row_on(true, ready);
    let failed = row(json!({"state": "failed", "reason": "audio device \"usb\" is not present"}));
    assert!(
        failed.contains(
            "failed: audio device \"usb\" is not present; dictation opens the microphone on press"
        ),
        "{failed}"
    );
    assert!(
        row(json!({"state": "off", "reason": null}))
            .contains("off ([audio] keep_microphone_ready)")
    );
    assert!(
        row(json!({"state": "closed", "reason": "the session is locked"}))
            .contains("closed: the session is locked")
    );
    // QA81-3: with PipeWire gone a press cannot open the microphone
    // either, so the row names PipeWire and promises nothing.
    let gone = row_on(
        false,
        json!({"state": "failed", "reason": "PipeWire is not reachable: PipeWire went away"}),
    );
    assert!(
        gone.ends_with("failed: PipeWire is not reachable: PipeWire went away"),
        "{gone}"
    );
}

/// QA81-1: an open ring says whether a screen lock closes it, and
/// warns when nothing would.
#[test]
fn the_microphone_ready_row_names_the_lock_signal() {
    for (signal, says) in [
        ("compositor", "closes when the screen locks"),
        (
            "logind",
            "closes on a lock only where the locker sets logind's LockedHint",
        ),
        (
            "none",
            "no lock signal: stays open while the screen is locked",
        ),
    ] {
        let ready = json!({"state": "open", "reason": null, "lock_signal": signal});
        let report = human(&json!({ "audio": { "pipewire": true, "microphone_ready": ready } }));
        let row = report
            .lines()
            .find(|l| l.starts_with("microphone ready"))
            .unwrap();
        assert!(
            row.ends_with(&format!(
                "open: takes start 450 ms before the press; {says}"
            )),
            "{row}"
        );
    }
}

/// fn-91 R4: the doctor names the Hyprland instance in use and a stale
/// signature in the daemon's environment.
#[test]
fn the_compositor_row_names_the_instance_and_a_stale_environment() {
    let row = |instance: serde_json::Value| {
        human(&json!({ "insertion": { "compositor": instance } }))
            .lines()
            .find(|l| l.starts_with("compositor"))
            .expect("a compositor row")
            .to_string()
    };
    let current =
        json!({"signature": "abc", "environment_signature": "abc", "environment_stale": false});
    assert!(row(current).ends_with("Hyprland instance abc"));
    let stale =
        json!({"signature": "new", "environment_signature": "old", "environment_stale": true});
    assert!(row(stale).ends_with(
        "Hyprland instance new; the environment's old is stale (the compositor restarted)"
    ));
    let other = json!({"signature": "live", "environment_signature": "other",
        "environment_stale": true, "environment_other_display": true});
    assert!(
        row(other).ends_with(
            "Hyprland instance live; the environment's other belongs to another display"
        )
    );
    let none =
        json!({"signature": null, "environment_signature": "old", "environment_stale": true});
    assert!(
        row(none)
            .ends_with("no Hyprland instance answers for this display (the environment names old)")
    );
    assert!(!human(&json!({})).contains("\ncompositor"));
}

#[test]
fn engine_rows_show_device_kind_probe_verdict_and_integrated_hint() {
    let report = json!({
        "engines": [
            {
                "binary": "dettivo-engine-parakeet",
                "running": true,
                "backend": "cpu",
                "warm": true,
                "model": "/m/parakeet.gguf",
                "device_kind": "cpu",
                "reason": "CPU faster than integrated GPU AMD Radeon 610M (151 ms CPU vs 266 ms Vulkan, auto probe)"
            },
            {
                "binary": "dettivo-engine-whisper",
                "running": true,
                "backend": "vulkan",
                "warm": true,
                "model": "/m/whisper.bin",
                "device_kind": "discrete",
                "device_name": "NVIDIA GeForce RTX 4090",
                "reason": "Vulkan backend built in"
            },
            {
                "binary": "dettivo-engine-nemotron",
                "running": true,
                "backend": "vulkan",
                "warm": true,
                "model": "/m/nemotron.gguf",
                "device_kind": "integrated",
                "device_name": "AMD Radeon 610M",
                "backend_preference": "auto",
                "backend_hint": "integrated GPU under auto; set [engines.diarize] backend = \"cpu\" if CPU is faster",
                "reason": "ggml Vulkan device 0 loaded the model (AMD Radeon 610M)"
            },
            {
                "binary": "dettivo-engine-llm",
                "running": true,
                "backend": "vulkan",
                "warm": true,
                "model": "/m/qwen.gguf",
                "device_kind": "integrated",
                "device_name": "AMD Radeon 610M",
                "backend_preference": "vulkan",
                "reason": "Vulkan device Vulkan0 (AMD Radeon 610M)"
            }
        ],
        "backend_probe": {
            "cache_path": "/home/u/.cache/dettivo/backend-probe.json",
            "entries": [
                {
                    "engine": "dettivo-engine-parakeet",
                    "model": "parakeet.gguf",
                    "winner": "cpu",
                    "device_name": "AMD Radeon 610M",
                    "cpu_ms": 150.7,
                    "vulkan_ms": 266.1
                }
            ]
        }
    });
    let text = human(&report);
    assert!(
        text.contains("dettivo-engine-parakeet running on cpu, warm; CPU faster than integrated GPU AMD Radeon 610M"),
        "{text}"
    );
    assert!(
        text.contains(
            "dettivo-engine-whisper running on vulkan (NVIDIA GeForce RTX 4090, discrete), warm; Vulkan backend built in"
        ),
        "{text}"
    );
    assert!(
        text.contains("dettivo-engine-nemotron running on vulkan (AMD Radeon 610M, integrated), warm; ggml Vulkan device 0 loaded the model (AMD Radeon 610M); hint: integrated GPU under auto; set [engines.diarize] backend = \"cpu\" if CPU is faster"),
        "{text}"
    );
    assert!(
        text.contains("dettivo-engine-llm running on vulkan (AMD Radeon 610M, integrated), warm; Vulkan device Vulkan0 (AMD Radeon 610M)\n"),
        "explicit vulkan on integrated GPU must not print an auto hint:\n{text}"
    );
    assert!(
        text.contains("probe     dettivo-engine-parakeet [parakeet.gguf] -> cpu (151 ms CPU vs 266 ms Vulkan on AMD Radeon 610M)"),
        "{text}"
    );
    assert!(
        text.contains(
            "probe     cache /home/u/.cache/dettivo/backend-probe.json (remove to re-probe)"
        ),
        "{text}"
    );

    // Parked CPU engine with no cache entry yet still shows the cache path.
    let parked = json!({
        "engines": [{
            "binary": "dettivo-engine-parakeet",
            "running": true,
            "backend": "cpu",
            "warm": true,
            "device_kind": "cpu",
            "reason": "CPU while probing integrated GPU (AMD Radeon 610M)"
        }],
        "backend_probe": {
            "cache_path": "/home/u/.cache/dettivo/backend-probe.json",
            "entries": []
        }
    });
    assert!(
        human(&parked).contains("probe     cache /home/u/.cache/dettivo/backend-probe.json"),
        "{}",
        human(&parked)
    );
}
