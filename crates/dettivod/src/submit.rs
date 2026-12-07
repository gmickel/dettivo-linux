//! What a dictation does around its insertion (ADR 0108): the clipboard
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

/// The text to type and the text as said, each with the clipboard's text in
/// place of `phrase`: `joined` is `said` joined to the previous take, and
/// the clipboard goes in after the join so a join never lowers its first
/// letter. The clipboard is read at most once.
pub fn with_clipboard_joined<'a>(
    joined: &'a str,
    said: &'a str,
    phrase: &str,
    read: impl FnOnce() -> Option<String>,
) -> (Cow<'a, str>, Cow<'a, str>) {
    let mut read = Some(read);
    let mut clip: Option<Option<String>> = None;
    let mut once = || {
        clip.get_or_insert_with(|| read.take().and_then(|r| r()))
            .clone()
    };
    (
        with_clipboard(joined, phrase, &mut once),
        with_clipboard(said, phrase, &mut once),
    )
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
    /// The id of the Return waiting (or armed while its take is being
    /// inserted) and the take it follows; `None` once sent or dropped.
    pending: Mutex<Option<(u64, String)>>,
    wake: Condvar,
    next: AtomicU64,
}

/// A Return armed before insertion starts, so a cancel during paste-restore
/// drops it before the Return thread is ever spawned. Dropping without
/// calling [`schedule`](Self::schedule) disarms it automatically.
pub struct PendingSubmit {
    submits: Arc<Submits>,
    id: u64,
    committed: bool,
}

impl PendingSubmit {
    /// Presses Return in `window` after `delay` if this armed Return was not
    /// cancelled or replaced while the text was being inserted.
    pub fn schedule(
        mut self,
        service: Arc<Service>,
        settings: Settings,
        window: Window,
        delay: Duration,
    ) {
        self.committed = true;
        let still_armed = self
            .submits
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|(i, _)| *i)
            == Some(self.id);
        if !still_armed {
            tracing::info!("submit dropped during insertion before its Return");
            return;
        }
        let me = self.submits.clone();
        let id = self.id;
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
            self.submits.disarm(id);
        }
    }
}

impl Drop for PendingSubmit {
    fn drop(&mut self) {
        if !self.committed {
            self.submits.disarm(self.id);
        }
    }
}

impl Submits {
    /// Reserves the pending slot for `job_id` before insertion begins, so a
    /// cancel during delivery (including clipboard paste restore) drops the
    /// Return before it is scheduled.
    pub fn arm(self: &Arc<Self>, job_id: &str) -> PendingSubmit {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        *self.pending.lock().unwrap_or_else(|p| p.into_inner()) = Some((id, job_id.to_string()));
        self.wake.notify_all();
        PendingSubmit {
            submits: self.clone(),
            id,
            committed: false,
        }
    }

    fn disarm(&self, id: u64) {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        if g.as_ref().map(|(i, _)| *i) == Some(id) {
            *g = None;
            drop(g);
            self.wake.notify_all();
        }
    }

    /// Presses Return in `window` after `delay`, unless [`cancel`]
    /// (Self::cancel) comes first. A later schedule replaces one waiting.
    #[cfg(test)]
    pub fn schedule(
        self: &Arc<Self>,
        job_id: &str,
        service: Arc<Service>,
        settings: Settings,
        window: Window,
        delay: Duration,
    ) {
        self.arm(job_id).schedule(service, settings, window, delay);
    }

    /// Waits until `deadline` while the Return `id` is still the one
    /// waiting; true when it is still due, and it is then no longer pending.
    fn wait_out(&self, id: u64, deadline: Instant) -> bool {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if g.as_ref().map(|(i, _)| *i) != Some(id) {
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

    /// Drops the Return waiting, when it follows the take `expected_job_id`
    /// names (any take without one); that take's job id when one was dropped.
    pub fn cancel(&self, expected_job_id: Option<&str>) -> Option<String> {
        let mut g = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        if expected_job_id.is_some_and(|id| g.as_ref().is_none_or(|(_, job)| job != id)) {
            return None;
        }
        let dropped = g.take().map(|(_, job)| job);
        drop(g);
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

    #[test]
    fn a_joined_take_keeps_the_clipboard_verbatim_and_reads_it_once() {
        let reads = std::cell::Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            Some("The Client".to_string())
        };
        let (typed, said) =
            with_clipboard_joined(" my clipboard", "My clipboard", "my clipboard", read);
        assert_eq!(
            typed, " The Client",
            "the join lowered the phrase, not the clipboard"
        );
        assert_eq!(said, "The Client");
        assert_eq!(reads.get(), 1);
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
            "job_dict_1",
            service.clone(),
            Settings::default(),
            w.clone(),
            Duration::from_millis(20),
        );
        assert_eq!(
            wait_for(&file).as_deref(),
            Some("\n"),
            "the mock writes a Return as an empty line"
        );
        assert_eq!(submits.cancel(None), None, "nothing waits once it was sent");

        let (service, file, _dir) = mock_service();
        let submits = Arc::new(Submits::default());
        submits.schedule(
            "job_dict_2",
            service,
            Settings::default(),
            w,
            Duration::from_millis(300),
        );
        assert_eq!(
            submits.cancel(Some("job_dict_3")),
            None,
            "another take's Return stays"
        );
        assert_eq!(
            submits.cancel(Some("job_dict_2")).as_deref(),
            Some("job_dict_2")
        );
        assert_eq!(submits.cancel(None), None);
        std::thread::sleep(Duration::from_millis(500));
        assert!(!file.exists(), "a cancelled Return is never sent");
    }

    #[test]
    fn cancel_during_insertion_or_dropped_ticket_prevents_return() {
        let (service, file, _dir) = mock_service();
        let submits = Arc::new(Submits::default());
        let w = window(&service);

        // Armed before service.insert; cancelled while paste restore sleeps.
        let ticket = submits.arm("job_dict_10");
        assert_eq!(
            submits.cancel(Some("job_dict_10")).as_deref(),
            Some("job_dict_10")
        );
        ticket.schedule(
            service.clone(),
            Settings::default(),
            w.clone(),
            Duration::from_millis(10),
        );
        std::thread::sleep(Duration::from_millis(60));
        assert!(
            !file.exists(),
            "cancel during insertion must suppress Return"
        );

        // Dropped without scheduling (e.g. insertion refused / clipboard fallback).
        let ticket = submits.arm("job_dict_11");
        drop(ticket);
        assert_eq!(
            submits.cancel(None),
            None,
            "dropping disarms pending submit"
        );
    }
}
