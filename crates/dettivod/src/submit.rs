//! What a dictation does around its insertion (ADR 0107): the clipboard
//! phrase replaced by the clipboard's text before the text is typed, and
//! the Return `[insert] submit_apps` sends after the text, waiting
//! `submit_delay_ms` on a thread of its own so the session finishes at
//! once and a cancel meanwhile (`dictation.cancel`, the cancel chord)
//! keeps the text and drops the Return.

use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use dettivo_insert::chain::Guards;
use dettivo_insert::{Service, Settings};

/// `text` with every use of `phrase` replaced by the clipboard's text,
/// verbatim. The clipboard is read once, and only when the phrase is used;
/// an empty or unreadable clipboard leaves the text as it is.
pub fn with_clipboard<'a>(
    text: &'a str,
    phrase: &str,
    read: impl FnOnce() -> Option<String>,
) -> Cow<'a, str> {
    use dettivo_language::phrase::replace;
    if replace(text, phrase, "").is_none() {
        return Cow::Borrowed(text);
    }
    match read().filter(|clip| !clip.is_empty()) {
        Some(clip) => replace(text, phrase, &clip).map_or(Cow::Borrowed(text), Cow::Owned),
        None => {
            tracing::info!("clipboard phrase left as said: the clipboard holds no text");
            Cow::Borrowed(text)
        }
    }
}

/// The window a Return goes to: the guards of the take it follows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Window {
    /// The app id.
    pub app_id: String,
    /// The process id, when the probe named it.
    pub pid: Option<String>,
    /// The window's identity, when the probe named it.
    pub window: Option<String>,
}

/// The Return waiting to be sent, one at a time.
#[derive(Default)]
pub struct Submits {
    /// The id of the Return waiting; `None` once sent or dropped.
    pending: Mutex<Option<u64>>,
    wake: Condvar,
    next: AtomicU64,
}

impl Submits {
    /// Presses Return in `window` after `delay`, unless [`cancel`]
    /// (Self::cancel) comes first. A later schedule replaces one waiting.
    pub fn schedule(
        self: &Arc<Self>,
        service: Arc<Service>,
        settings: Settings,
        window: Window,
        delay: Duration,
    ) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        *self.pending.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
        self.wake.notify_all();
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("dictation-submit".into())
            .spawn(move || {
                if !me.wait_out(id, Instant::now() + delay) {
                    tracing::info!("submit dropped before its Return");
                    return;
                }
                let guards = Guards {
                    app_id: Some(&window.app_id),
                    pid: window.pid.as_deref(),
                    window: window.window.as_deref(),
                };
                match service.press_return(&settings, &guards) {
                    Ok(backend) => tracing::info!(backend, "submit: Return sent"),
                    Err(reason) => tracing::info!(reason = %reason, "submit: no Return"),
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "submit thread did not start");
        }
    }

    /// Waits until `deadline` while the Return `id` is still the one
    /// waiting; true when it is still due, and it is then no longer pending.
    fn wait_out(&self, id: u64, deadline: Instant) -> bool {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if *g != Some(id) {
                return false;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                *g = None;
                return true;
            }
            g = self
                .wake
                .wait_timeout(g, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Drops the Return waiting; true when there was one.
    pub fn cancel(&self) -> bool {
        let dropped = self
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .is_some();
        self.wake.notify_all();
        dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_is_read_only_when_the_phrase_is_said() {
        let read = || -> Option<String> { panic!("the clipboard was read") };
        assert_eq!(
            with_clipboard("plain text", "my clipboard", read),
            "plain text"
        );
        assert_eq!(with_clipboard("my clipboard", "", read), "my clipboard");
        let clip = || Some("https://example.com/a?b=1".to_string());
        assert_eq!(
            with_clipboard("Open my clipboard, please.", "my clipboard", clip),
            "Open https://example.com/a?b=1, please."
        );
        assert_eq!(
            with_clipboard("Open my clipboard.", "my clipboard", || None),
            "Open my clipboard."
        );
        assert_eq!(
            with_clipboard("Open my clipboard.", "my clipboard", || Some(String::new())),
            "Open my clipboard."
        );
    }

    fn mock_service() -> (Arc<Service>, std::path::PathBuf, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("inserted.txt");
        let mock = dettivo_insert::Mock {
            inserted_file: file.clone(),
        };
        let service = Arc::new(Service::new(move || dettivo_insert::Session {
            mock: Some(mock.clone()),
            mock_focus: true,
            ..dettivo_insert::Session::default()
        }));
        (service, file, dir)
    }

    fn window(service: &Service) -> Window {
        let probed = service.probe(&service.session(), &Settings::default());
        let target = probed.target.expect("the mock focus");
        Window {
            app_id: target.app_id,
            pid: target.pid.map(|p| p.to_string()),
            window: probed.window,
        }
    }

    fn wait_for(file: &std::path::Path) -> Option<String> {
        for _ in 0..100 {
            if let Ok(text) = std::fs::read_to_string(file) {
                return Some(text);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn the_return_follows_the_delay_unless_cancelled() {
        let (service, file, _dir) = mock_service();
        let submits = Arc::new(Submits::default());
        let w = window(&service);
        submits.schedule(
            service.clone(),
            Settings::default(),
            w.clone(),
            Duration::from_millis(20),
        );
        assert_eq!(
            wait_for(&file).as_deref(),
            Some("\n\n"),
            "the mock types a Return as an empty line"
        );
        assert!(!submits.cancel(), "nothing waits once it was sent");

        let (service, file, _dir) = mock_service();
        let submits = Arc::new(Submits::default());
        submits.schedule(service, Settings::default(), w, Duration::from_millis(300));
        assert!(submits.cancel());
        assert!(!submits.cancel());
        std::thread::sleep(Duration::from_millis(500));
        assert!(!file.exists(), "a cancelled Return is never sent");
    }
}
