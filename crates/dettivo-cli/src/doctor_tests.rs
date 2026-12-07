use super::*;

#[test]
fn the_session_facts_follow_the_environment() {
    let hypr = |k: &str| match k {
        "HYPRLAND_INSTANCE_SIGNATURE" => Some("sig".to_string()),
        "XDG_SESSION_TYPE" => Some("wayland".to_string()),
        _ => None,
    };
    assert_eq!(
        session_facts(hypr),
        json!({ "compositor": "Hyprland", "session": "wayland" })
    );
    let x11 = |k: &str| match k {
        "XDG_CURRENT_DESKTOP" => Some("GNOME:ubuntu".to_string()),
        "DISPLAY" => Some(":0".to_string()),
        _ => None,
    };
    assert_eq!(
        session_facts(x11),
        json!({ "compositor": "GNOME", "session": "x11" })
    );
}

#[test]
fn portal_interfaces_are_read_from_the_introspection() {
    let text = "NAME                                TYPE      SIGNATURE\norg.freedesktop.DBus.Peer           interface -\norg.freedesktop.portal.GlobalShortcuts interface -\n.BindShortcuts                      method    osa(sa{sv})sa{sv} o\norg.freedesktop.portal.Settings     interface -\n";
    let got = portal_interfaces(text);
    assert_eq!(
        got,
        [
            "org.freedesktop.portal.GlobalShortcuts",
            "org.freedesktop.portal.Settings"
        ]
    );
}

#[test]
fn models_are_counted_per_provider_and_the_provider_order_is_kept() {
    let status = json!({ "models_dir": "/m", "catalogue_version": 1, "models": [
        { "provider": "whisper", "id": "tiny.en", "readiness": "ready", "is_selected": false },
        { "provider": "whisper", "id": "large-v3-turbo", "readiness": "missing", "is_selected": true },
        { "provider": "parakeet", "id": "parakeet-v3", "readiness": "quarantined", "is_selected": false },
    ]});
    let facts = models_facts(&status);
    assert_eq!(facts["selected"]["id"], "large-v3-turbo");
    assert_eq!(facts["providers"][0]["provider"], "parakeet");
    assert_eq!(facts["providers"][0]["quarantined"], 1);
    assert_eq!(facts["providers"][1]["ready"], 1);
    assert_eq!(facts["providers"][1]["selected"], "large-v3-turbo");
    assert_eq!(facts["vad"]["model"], "whisper/silero-vad");
    assert_eq!(facts["vad"]["readiness"], "missing");
    assert_eq!(
        facts["vad"]["action"],
        "dettivo speech download --model silero-vad"
    );
    let ready =
        json!({"models": [{"provider": "whisper", "id": "silero-vad", "readiness": "ready"}]});
    assert_eq!(models_facts(&ready)["vad"]["action"], Value::Null);
    let providers = json!({ "selected": "auto", "providers": [
        { "id": "local", "available": false, "detail": "not downloaded", "hint": "dettivo llm download", "model": "qwen3-4b" },
        { "id": "ollama", "available": true, "model": "qwen3:4b" },
    ]});
    let llm = llm_facts(
        &providers,
        json!({ "running": false }),
        &json!({ "models": [] }),
    );
    assert_eq!(llm["provider_order"][0]["id"], "local");
    assert_eq!(llm["provider_order"][1]["available"], true);
    assert_eq!(llm["local_hint"], "dettivo llm download");
    assert_eq!(llm["engine"]["running"], false);
}
