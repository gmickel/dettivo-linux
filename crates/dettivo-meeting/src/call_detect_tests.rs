use std::collections::BTreeMap;

use super::*;

fn s(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn app(pid: u32, app_name: &str, binary: &str) -> MicActivity {
    MicActivity {
        pid: Some(pid),
        app_name: app_name.into(),
        binary: binary.into(),
        browser_host: None,
    }
}

fn browser_app(pid: u32, app_name: &str, binary: &str, host: Option<&str>) -> MicActivity {
    MicActivity {
        pid: Some(pid),
        app_name: app_name.into(),
        binary: binary.into(),
        browser_host: host.map(str::to_string),
    }
}

#[test]
fn known_desktop_app_triggers_offer_after_two_seconds() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig::default();
    let t0 = Instant::now();
    let zoom = [app(4242, "ZOOM VoiceEngine", "zoom")];

    assert!(det.tick(t0, &zoom, None, false, &cfg, false).is_empty());
    assert!(
        det.tick(t0 + ms(1900), &zoom, None, false, &cfg, false)
            .is_empty()
    );
    let events = det.tick(t0 + s(2), &zoom, None, false, &cfg, false);
    assert_eq!(events.len(), 1);
    match &events[0] {
        CallEvent::Offer(offer) => {
            assert_eq!(offer.app_key, "zoom");
            assert_eq!(offer.app_name, "Zoom");
            assert_eq!(offer.inferred_title, "Zoom call");
            assert!(!offer.downgraded_from_auto);
        }
        other => panic!("expected Offer, got {other:?}"),
    }
    assert!(det.active_offer().is_some());
}

#[test]
fn known_web_meeting_host_triggers_at_two_seconds_and_unknown_browser_at_twenty() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig::default();
    let t0 = Instant::now();
    let chrome = [app(5001, "Google Chrome", "chrome")];

    // Known web host: meet.google.com triggers at 2 s.
    assert!(
        det.tick(t0, &chrome, Some("meet.google.com"), false, &cfg, false)
            .is_empty()
    );
    let events = det.tick(
        t0 + s(2),
        &chrome,
        Some("meet.google.com"),
        false,
        &cfg,
        false,
    );
    assert!(matches!(
        &events[..],
        [CallEvent::Offer(o)] if o.app_key == "meet.google.com" && o.app_name == "Google Meet"
    ));

    // Fresh detector with an unknown web host: waits full 20 s.
    let mut det2 = CallDetector::new(1000);
    assert!(
        det2.tick(t0, &chrome, Some("chatgpt.com"), false, &cfg, false)
            .is_empty()
    );
    assert!(
        det2.tick(t0 + s(19), &chrome, Some("chatgpt.com"), false, &cfg, false)
            .is_empty()
    );
    let events = det2.tick(t0 + s(20), &chrome, Some("chatgpt.com"), false, &cfg, false);
    assert!(matches!(
        &events[..],
        [CallEvent::Offer(o)] if o.app_key == "browser:chrome" && o.browser_host.as_deref() == Some("chatgpt.com")
    ));
}

#[test]
fn brief_mic_dropout_does_not_reset_detection() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig::default();
    let t0 = Instant::now();
    let slack = [app(5100, "Slack", "slack")];

    assert!(det.tick(t0, &slack, None, false, &cfg, false).is_empty());
    // Drops for 1.5 s (<= 2 s grace) then returns at 2.1 s.
    assert!(
        det.tick(t0 + ms(500), &[], None, false, &cfg, false)
            .is_empty()
    );
    assert!(
        det.tick(t0 + ms(1800), &[], None, false, &cfg, false)
            .is_empty()
    );
    let events = det.tick(t0 + ms(2000), &slack, None, false, &cfg, false);
    assert!(matches!(&events[..], [CallEvent::Offer(o)] if o.app_key == "slack"));

    // Gap longer than 2 s resets the candidate.
    let mut det2 = CallDetector::new(1000);
    assert!(det2.tick(t0, &slack, None, false, &cfg, false).is_empty());
    assert!(
        det2.tick(t0 + ms(2100), &[], None, false, &cfg, false)
            .is_empty()
    );
    assert!(
        det2.tick(t0 + ms(2500), &slack, None, false, &cfg, false)
            .is_empty()
    );
    let events = det2.tick(t0 + ms(4500), &slack, None, false, &cfg, false);
    assert!(matches!(&events[..], [CallEvent::Offer(_)]));
}

#[test]
fn dismissed_offer_snoozes_until_app_is_off_mic_for_sixty_seconds() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig::default();
    let t0 = Instant::now();
    let zoom = [app(4242, "Zoom", "zoom")];

    det.tick(t0, &zoom, None, false, &cfg, false);
    let events = det.tick(t0 + s(2), &zoom, None, false, &cfg, false);
    let offer_id = match &events[0] {
        CallEvent::Offer(o) => o.offer_id.clone(),
        other => panic!("expected Offer, got {other:?}"),
    };
    assert!(det.dismiss(&offer_id, t0 + s(2)));
    assert!(det.active_offer().is_none());

    // Still on mic: stays snoozed.
    assert!(
        det.tick(t0 + s(10), &zoom, None, false, &cfg, false)
            .is_empty()
    );
    // Off mic for 59 s: still snoozed.
    assert!(
        det.tick(t0 + s(11), &[], None, false, &cfg, false)
            .is_empty()
    );
    assert!(
        det.tick(t0 + s(70), &[], None, false, &cfg, false)
            .is_empty()
    );
    assert!(
        det.tick(t0 + s(70), &zoom, None, false, &cfg, false)
            .is_empty()
    );
    // Off mic for 60 s continuously: snooze clears, next 2 s triggers a new offer.
    assert!(
        det.tick(t0 + s(71), &[], None, false, &cfg, false)
            .is_empty()
    );
    assert!(
        det.tick(t0 + s(131), &[], None, false, &cfg, false)
            .is_empty()
    );
    assert!(
        det.tick(t0 + s(132), &zoom, None, false, &cfg, false)
            .is_empty()
    );
    let events = det.tick(t0 + s(134), &zoom, None, false, &cfg, false);
    assert!(matches!(&events[..], [CallEvent::Offer(o)] if o.offer_id != offer_id));
}

#[test]
fn disclosure_gate_downgrades_auto_to_offer_until_acknowledged() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig {
        mode: AutoMode::Auto,
        ..Default::default()
    };
    let t0 = Instant::now();
    let zoom = [app(4242, "Zoom", "zoom")];

    det.tick(t0, &zoom, None, false, &cfg, false);
    let events = det.tick(t0 + s(2), &zoom, None, false, &cfg, false);
    assert!(matches!(
        &events[..],
        [CallEvent::Offer(o)] if o.downgraded_from_auto
    ));

    // With disclosure acknowledged, `auto` emits AutoStart directly.
    let mut det2 = CallDetector::new(1000);
    det2.tick(t0, &zoom, None, false, &cfg, true);
    let events = det2.tick(t0 + s(2), &zoom, None, false, &cfg, true);
    assert!(matches!(
        &events[..],
        [CallEvent::AutoStart { app_key, .. }] if app_key == "zoom"
    ));
}

#[test]
fn auto_end_waits_for_end_grace_and_survives_browser_unfocus() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig {
        mode: AutoMode::Auto,
        end_grace: s(30),
        ..Default::default()
    };
    let t0 = Instant::now();
    let chrome = [app(5001, "Chrome", "chrome")];

    det.tick(t0, &chrome, Some("meet.google.com"), false, &cfg, true);
    let events = det.tick(
        t0 + s(2),
        &chrome,
        Some("meet.google.com"),
        false,
        &cfg,
        true,
    );
    assert!(matches!(&events[..], [CallEvent::AutoStart { .. }]));
    det.track_meeting("mtg_1".into(), "meet.google.com", "Google Meet".into());

    // User alt-tabs to editor (browser_host = None), but Chrome still holds mic.
    assert!(
        det.tick(t0 + s(60), &chrome, None, true, &cfg, true)
            .is_empty(),
        "focusing another app must not end an active browser call"
    );

    // Call hangs up: Chrome leaves mic at t0 + 100 s.
    assert!(
        det.tick(t0 + s(100), &[], None, true, &cfg, true)
            .is_empty()
    );
    assert!(
        det.tick(t0 + s(129), &[], None, true, &cfg, true)
            .is_empty()
    );
    let events = det.tick(t0 + s(130), &[], None, true, &cfg, true);
    assert_eq!(
        events,
        vec![CallEvent::CallEnded {
            meeting_id: "mtg_1".into(),
            app_key: "meet.google.com".into(),
            app_name: "Google Meet".into(),
        }]
    );
}

#[test]
fn ignores_dettivo_own_mic_stream_and_honors_per_app_overrides() {
    let mut det = CallDetector::new(1000);
    let mut apps_cfg = BTreeMap::new();
    apps_cfg.insert("discord".into(), AutoMode::Off);
    let cfg = CallDetectConfig {
        mode: AutoMode::Offer,
        end_grace: s(30),
        apps: apps_cfg,
    };
    let t0 = Instant::now();
    let streams = [
        app(1000, "My Mic", "anything"),
        app(9999, "Dettivo", "dettivod"),
        app(5555, "Discord", "discord"),
    ];

    assert!(det.tick(t0, &streams, None, false, &cfg, true).is_empty());
    assert!(
        det.tick(t0 + s(25), &streams, None, false, &cfg, true)
            .is_empty(),
        "self PID, dettivo binary, and overridden-off Discord must never trigger"
    );
}

#[test]
fn stale_candidate_never_fires_after_mic_release_or_per_app_disable() {
    let mut det = CallDetector::new(1000);
    let mut cfg = CallDetectConfig {
        mode: AutoMode::Auto,
        ..Default::default()
    };
    let t0 = Instant::now();
    let zoom = [app(4242, "Zoom", "zoom")];

    assert!(det.tick(t0, &zoom, None, false, &cfg, true).is_empty());
    assert!(
        det.tick(t0 + s(1), &zoom, None, false, &cfg, true)
            .is_empty()
    );
    // Zoom leaves mic at t0 + 2 s: must NOT fire while absent.
    assert!(det.tick(t0 + s(2), &[], None, false, &cfg, true).is_empty());

    // Per-app override turns Zoom off at t0 + 2.5 s while Zoom returns: must NOT fire.
    cfg.apps.insert("zoom".into(), AutoMode::Off);
    assert!(
        det.tick(t0 + ms(2500), &zoom, None, false, &cfg, true)
            .is_empty()
    );
}

#[test]
fn disabling_detection_never_stops_live_recording_and_snooze_expires_on_boundary() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig {
        mode: AutoMode::Auto,
        end_grace: s(30),
        ..Default::default()
    };
    let t0 = Instant::now();
    let zoom = [app(4242, "Zoom", "zoom")];

    det.tick(t0, &zoom, None, false, &cfg, true);
    let ev = det.tick(t0 + s(2), &zoom, None, false, &cfg, true);
    assert!(matches!(&ev[..], [CallEvent::AutoStart { .. }]));
    det.track_meeting("mtg_1".into(), "zoom", "Zoom".into());

    // User turns detection off while meeting is recording: must NOT emit CallEnded.
    let off_cfg = CallDetectConfig {
        mode: AutoMode::Off,
        end_grace: s(30),
        apps: BTreeMap::new(),
    };
    assert!(
        det.tick(t0 + s(10), &[], None, true, &off_cfg, true)
            .is_empty()
    );
    assert!(
        det.tick(t0 + s(60), &[], None, true, &off_cfg, true)
            .is_empty()
    );

    // Snooze expiry when app returns on the exact 60 s boundary.
    let mut det2 = CallDetector::new(1000);
    let offer_cfg = CallDetectConfig::default();
    det2.tick(t0, &zoom, None, false, &offer_cfg, false);
    let ev = det2.tick(t0 + s(2), &zoom, None, false, &offer_cfg, false);
    let id = match &ev[0] {
        CallEvent::Offer(o) => o.offer_id.clone(),
        other => panic!("expected Offer, got {other:?}"),
    };
    assert!(det2.dismiss(&id, t0 + s(2)));
    // Off mic from t0 + 2 s, returns at t0 + 62 s (exact 60 s boundary): snooze clears.
    assert!(
        det2.tick(t0 + s(62), &zoom, None, false, &offer_cfg, false)
            .is_empty()
    );
    let ev2 = det2.tick(t0 + s(64), &zoom, None, false, &offer_cfg, false);
    assert!(matches!(&ev2[..], [CallEvent::Offer(_)]));
}

#[test]
fn browser_window_matcher_rejects_mismatched_browser() {
    let chrome = app(5001, "Google Chrome", "chrome");
    assert!(browser_matches_window(&chrome, "google-chrome", Some(5001)));
    assert!(browser_matches_window(&chrome, "google-chrome", None));
    assert!(!browser_matches_window(&chrome, "firefox", Some(6002)));
    assert!(!browser_matches_window(&chrome, "firefox", None));
}

#[test]
fn browser_host_is_scoped_per_browser_and_unfocus_preserves_host_override() {
    let mut det = CallDetector::new(1000);
    let mut apps_cfg = BTreeMap::new();
    apps_cfg.insert("meet.google.com".into(), AutoMode::Offer);
    apps_cfg.insert("firefox".into(), AutoMode::Off);
    let cfg = CallDetectConfig {
        mode: AutoMode::Auto,
        end_grace: s(30),
        apps: apps_cfg,
    };
    let t0 = Instant::now();
    // Chrome focused on meet.google.com while Firefox (disabled) also holds mic.
    let tick0 = [
        browser_app(5001, "Google Chrome", "chrome", Some("meet.google.com")),
        browser_app(6002, "Firefox", "firefox", None),
    ];
    assert!(det.tick(t0, &tick0, None, false, &cfg, true).is_empty());

    // User alt-tabs away before 2 s: Chrome keeps meet.google.com = Offer (never AutoStart).
    let tick2 = [
        browser_app(5001, "Google Chrome", "chrome", None),
        browser_app(6002, "Firefox", "firefox", None),
    ];
    let ev = det.tick(t0 + s(2), &tick2, None, false, &cfg, true);
    assert!(
        matches!(&ev[..], [CallEvent::Offer(o)] if o.app_key == "meet.google.com"),
        "expected Offer for meet.google.com (not AutoStart), got {ev:?}"
    );
}

#[test]
fn allows_auto_start_honors_browser_slug_host_alias_and_downgrade_overrides() {
    let mut det = CallDetector::new(1000);
    // Browser slug override (`chrome = auto`) while global mode is `offer`.
    let mut apps_cfg = BTreeMap::new();
    apps_cfg.insert("chrome".into(), AutoMode::Auto);
    let cfg = CallDetectConfig {
        mode: AutoMode::Offer,
        end_grace: s(30),
        apps: apps_cfg,
    };
    let t0 = Instant::now();
    let meet = [browser_app(
        5001,
        "Google Chrome",
        "chrome",
        Some("meet.google.com"),
    )];
    assert!(det.tick(t0, &meet, None, false, &cfg, true).is_empty());
    let ev = det.tick(t0 + s(2), &meet, None, false, &cfg, true);
    assert!(
        matches!(&ev[..], [CallEvent::AutoStart { app_key, .. }] if app_key == "meet.google.com")
    );
    assert!(det.allows_auto_start("meet.google.com", Some("meet.google.com"), &cfg));

    // Config changes mid-flight: explicit host override downgrades to Offer.
    let mut downgraded = cfg.clone();
    downgraded
        .apps
        .insert("meet.google.com".into(), AutoMode::Offer);
    assert!(!det.allows_auto_start("meet.google.com", Some("meet.google.com"), &downgraded));

    // Host alias override (`teams.live.com = auto` while canonical app_key is `teams.microsoft.com`).
    let mut det2 = CallDetector::new(1000);
    let mut alias_apps = BTreeMap::new();
    alias_apps.insert("teams.live.com".into(), AutoMode::Auto);
    let alias_cfg = CallDetectConfig {
        mode: AutoMode::Offer,
        end_grace: s(30),
        apps: alias_apps,
    };
    let teams = [browser_app(
        5001,
        "Google Chrome",
        "chrome",
        Some("teams.live.com"),
    )];
    assert!(
        det2.tick(t0, &teams, None, false, &alias_cfg, true)
            .is_empty()
    );
    let ev2 = det2.tick(t0 + s(2), &teams, None, false, &alias_cfg, true);
    assert!(
        matches!(&ev2[..], [CallEvent::AutoStart { app_key, .. }] if app_key == "teams.microsoft.com")
    );
    assert!(det2.allows_auto_start("teams.microsoft.com", Some("teams.live.com"), &alias_cfg));
}

#[test]
fn browser_host_change_replaces_identity_and_resets_trigger_timer() {
    let mut det = CallDetector::new(1000);
    let cfg = CallDetectConfig {
        mode: AutoMode::Auto,
        ..CallDetectConfig::default()
    };
    let t0 = Instant::now();
    let chrome = |h| [browser_app(5001, "Google Chrome", "chrome", Some(h))];
    let (meet, docs) = (chrome("meet.google.com"), chrome("docs.example.com"));
    assert!(det.tick(t0, &meet, None, false, &cfg, true).is_empty());
    // Switch at t=1s: no stale Meet at t=2s, and still under 20s at t=20s.
    for dt in [1, 2, 20] {
        assert!(
            det.tick(t0 + s(dt), &docs, None, false, &cfg, true)
                .is_empty(),
            "unexpected event at t={dt}s"
        );
    }
    // Triggers unknown browser 20s after host switch (t=21s) with new identity.
    let ev = det.tick(t0 + s(21), &docs, None, false, &cfg, true);
    assert!(
        matches!(
            &ev[..],
            [CallEvent::AutoStart { app_key, app_name, browser_host, .. }]
                if app_key == "browser:chrome"
                    && app_name == "docs.example.com"
                    && browser_host.as_deref() == Some("docs.example.com")
        ),
        "expected AutoStart for docs.example.com at t=21s, got {ev:?}"
    );
}
