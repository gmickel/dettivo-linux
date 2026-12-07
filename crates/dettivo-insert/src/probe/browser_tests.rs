use super::*;

#[test]
fn sanitize_strips_query_fragment_and_userinfo_and_rejects_non_http() {
    let page = sanitize_browser_url(
        "https://alice:secret@Mail.Google.COM:443/mail/u/0/?authuser=1&token=xyz#inbox",
    )
    .unwrap();
    assert_eq!(page.host, "mail.google.com");
    assert_eq!(page.url, "https://mail.google.com/mail/u/0/");
    assert!(!page.url.contains("secret"));
    assert!(!page.url.contains("token"));
    assert!(!page.url.contains("inbox"));

    assert!(sanitize_browser_url("chrome://settings").is_none());
    assert!(sanitize_browser_url("about:blank").is_none());
    assert!(sanitize_browser_url("file:///etc/passwd").is_none());
    assert!(sanitize_browser_url("javascript:alert(1)").is_none());
    assert!(sanitize_browser_url("not a url").is_none());
}

#[test]
fn browser_app_matching_covers_browsers_without_false_positives() {
    for app in [
        "chromium",
        "google-chrome",
        "brave-browser",
        "firefox",
        "org.mozilla.firefox",
        "app.zen_browser.zen",
        "vivaldi-stable",
        "microsoft-edge",
        "librewolf",
        "org.gnome.Epiphany",
    ] {
        assert!(is_browser_app(app), "{app} should be recognized");
    }
    for app in [
        "",
        "foot",
        "org.gnome.TextEditor",
        "Code",
        "Slack",
        "obsidian",
        "org.mozilla.Thunderbird",
    ] {
        assert!(!is_browser_app(app), "{app} should not be a browser");
    }
}

#[test]
fn focused_frame_selection_never_falls_back_to_unfocused_windows() {
    let same_title = vec![
        (false, "Gmail - Firefox".to_string()),
        (true, "Gmail - Firefox".to_string()),
    ];
    assert_eq!(
        select_focused_indices(&same_title, "Gmail - Firefox", false),
        vec![1]
    );

    let no_active = vec![
        (false, "Gmail - Firefox".to_string()),
        (false, "GitHub - Firefox".to_string()),
    ];
    assert_eq!(
        select_focused_indices(&no_active, "about:blank", false),
        Vec::<usize>::new()
    );
    assert_eq!(
        select_focused_indices(&no_active, "GitHub - Firefox", false),
        vec![1]
    );
    let dup_title = vec![(false, "Same".to_string()), (false, "Same".to_string())];
    assert_eq!(
        select_focused_indices(&dup_title, "Same", false),
        Vec::<usize>::new()
    );

    let single = vec![(false, "Linear".to_string())];
    assert_eq!(select_focused_indices(&single, "", false), vec![0]);
    assert_eq!(
        select_focused_indices(&single, "", true),
        Vec::<usize>::new()
    );

    let mut only_visible = atspi::StateSet::empty();
    only_visible.insert(State::Visible);
    assert!(!is_visible_document(only_visible));
    only_visible.insert(State::Showing);
    assert!(is_visible_document(only_visible));
}

#[test]
fn non_browser_windows_return_none_immediately() {
    let probe = AtspiBrowserProbe::default();
    let raw = RawWindow {
        app_id: "org.gnome.TextEditor".into(),
        pid: Some(4141),
        ..RawWindow::default()
    };
    let started = Instant::now();
    assert_eq!(probe.active_page(&raw), None);
    assert!(started.elapsed() < Duration::from_millis(20));
}

#[test]
fn slow_probe_fails_open_within_the_hard_timeout() {
    let started = Instant::now();
    let page = run_bounded(Duration::from_millis(40), async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        sanitize_browser_url("https://mail.google.com/mail")
    });
    assert_eq!(page, None);
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "elapsed {:?}",
        started.elapsed()
    );
}
