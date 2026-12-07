use super::*;
use crate::probe::RawWindow;
use crate::probe::browser::{BrowserPage, BrowserProbe};
use crate::session::Mock;

pub(super) fn window(app_id: &str, pid: u32, window: &str) -> Option<RawWindow> {
    Some(RawWindow {
        app_id: app_id.into(),
        pid: Some(pid),
        title: "t".into(),
        xwayland: false,
        window: Some(window.into()),
        ..RawWindow::default()
    })
}

pub(super) fn scripted_service(
    windows: Vec<Option<RawWindow>>,
) -> (Service, std::path::PathBuf, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("inserted.txt");
    let inserted = file.clone();
    let service = Service::new(move || Session {
        mock: Some(Mock {
            inserted_file: inserted.clone(),
        }),
        ..Session::default()
    });
    *service.scripted_probe.lock().unwrap() = windows.into();
    (service, file, dir)
}

fn request<'a>(text: &'a str, window: Option<&'a str>) -> Request<'a> {
    Request {
        text,
        as_dictated: None,
        mode: InsertMode::Raw,
        guards: Guards {
            app_id: Some("foot"),
            pid: Some("42"),
            window,
        },
        allow_self_target: false,
    }
}

#[test]
fn the_origin_is_checked_again_right_before_delivery() {
    let settings = Settings::default();
    let (service, file, _dir) =
        scripted_service(vec![window("foot", 42, "0x1"), window("foot", 42, "0x2")]);
    let done = service
        .insert(&settings, &request("hello", Some("0x1")))
        .unwrap();
    assert_eq!(done.outcome, InsertionOutcome::Failed);
    assert_eq!(
        done.reason.as_deref(),
        Some("target_changed: focus moved to foot")
    );
    assert!(!file.exists(), "nothing was typed");

    let (service, file, _dir) =
        scripted_service(vec![window("foot", 42, "0x1"), window("foot", 42, "0x1")]);
    let done = service
        .insert(&settings, &request("hello", Some("0x1")))
        .unwrap();
    assert_eq!(done.outcome, InsertionOutcome::Inserted);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello\n");
}

#[test]
fn the_window_guard_refuses_another_window_of_the_same_process() {
    let settings = Settings::default();
    let (service, file, _dir) = scripted_service(vec![window("foot", 42, "0x2")]);
    let err = service
        .insert(&settings, &request("hello", Some("0x1")))
        .unwrap_err();
    assert_eq!(err, "Frontmost window mismatch");
    assert!(!file.exists());
}

#[test]
fn injected_browser_probe_enriches_target_and_diagnostics_omits_it() {
    struct FakeBrowserProbe;
    impl BrowserProbe for FakeBrowserProbe {
        fn active_page(&self, raw: &RawWindow) -> Option<BrowserPage> {
            (raw.app_id == "firefox").then(|| BrowserPage {
                host: "mail.google.com".into(),
                url: "https://mail.google.com/mail/u/0/".into(),
            })
        }
    }
    let service = Service::with_browser_probe(Session::default, Arc::new(FakeBrowserProbe));
    *service.scripted_probe.lock().unwrap() =
        vec![window("firefox", 77, "0x9"), window("firefox", 77, "0x9")].into();
    let settings = Settings::default();
    let enriched = service.target(&settings).target.unwrap();
    assert_eq!(enriched.browser_host.as_deref(), Some("mail.google.com"));
    assert_eq!(
        enriched.browser_url.as_deref(),
        Some("https://mail.google.com/mail/u/0/")
    );

    let diag = service.target_without_browser(&settings).target.unwrap();
    assert_eq!(diag.browser_host, None);
    assert_eq!(diag.browser_url, None);
}
