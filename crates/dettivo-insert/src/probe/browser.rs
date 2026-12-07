//! Bounded AT-SPI web-document URL lookup for Linux browsers.
//!
//! When the focused window belongs to a web browser, this probe asks the
//! accessibility bus (`org.a11y.Bus`) for the active `Role::DocumentWeb`
//! node's URL attribute (`DocURL` / `URI`). It never descends into document
//! children and never reads page body text or password fields. Every D-Bus
//! call and the whole walk run under hard timeouts so an unresponsive
//! browser cannot stall hotkey capture or insertion.

use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};

use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
use atspi::proxy::document::DocumentProxy;
use atspi::{AccessibilityConnection, Role, State};
use url::Url;

use super::RawWindow;

/// Hard budget for a single AT-SPI D-Bus round trip.
pub const PER_CALL_TIMEOUT: Duration = Duration::from_millis(150);
/// Hard wall-clock budget for the entire browser URL probe.
pub const TOTAL_TIMEOUT: Duration = Duration::from_millis(350);

const MAX_DEPTH: usize = 12;
const MAX_NODES: usize = 128;

/// Platform-agnostic active browser page metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPage {
    /// Sanitized lowercase host name (e.g. `mail.google.com`).
    pub host: String,
    /// Sanitized `http`/`https` URL without userinfo, query string, or fragment.
    pub url: String,
}

/// Platform boundary for discovering the active browser page behind a focused
/// window. Linux implements it with AT-SPI; other platforms can supply their
/// own native probe behind the same trait.
pub trait BrowserProbe: Send + Sync {
    /// Returns the active browser page for `raw`, or `None` when the window is
    /// not a browser, the probe is unavailable, or the lookup times out.
    fn active_page(&self, raw: &RawWindow) -> Option<BrowserPage>;
}

/// Linux AT-SPI browser probe with hard per-call and total timeouts.
#[derive(Debug, Clone, Copy)]
pub struct AtspiBrowserProbe {
    /// Per-call D-Bus timeout.
    pub per_call_timeout: Duration,
    /// Total probe timeout.
    pub total_timeout: Duration,
}

impl Default for AtspiBrowserProbe {
    fn default() -> Self {
        Self {
            per_call_timeout: PER_CALL_TIMEOUT,
            total_timeout: TOTAL_TIMEOUT,
        }
    }
}

impl BrowserProbe for AtspiBrowserProbe {
    fn active_page(&self, raw: &RawWindow) -> Option<BrowserPage> {
        if !is_browser_app(&raw.app_id) || !session_bus_present() {
            return None;
        }
        let raw = raw.clone();
        let per_call = self.per_call_timeout;
        let total = self.total_timeout;
        run_bounded(
            total,
            async move { query_atspi(&raw, per_call, total).await },
        )
    }
}

/// Convenience helper for callers that want the active browser page for a
/// probed window using the default bounded AT-SPI probe.
pub fn probe_active_browser_page(raw: &RawWindow) -> Option<BrowserPage> {
    AtspiBrowserProbe::default().active_page(raw)
}

/// True when `app_id` (Wayland app id or X11 window class) names a web browser.
pub fn is_browser_app(app_id: &str) -> bool {
    let lower = app_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if matches!(
        lower.as_str(),
        "zen" | "zen-browser" | "app.zen_browser.zen" | "microsoft-edge" | "com.microsoft.edge"
    ) {
        return true;
    }
    lower.split(['.', '-', '_', ' ']).any(|seg| {
        matches!(
            seg,
            "firefox"
                | "chromium"
                | "chrome"
                | "brave"
                | "vivaldi"
                | "librewolf"
                | "floorp"
                | "waterfox"
                | "epiphany"
                | "qutebrowser"
                | "thorium"
                | "helium"
                | "opera"
                | "msedge"
        )
    })
}

/// Parses and sanitizes a browser URL, keeping only `http`/`https` schemes and
/// stripping userinfo, query parameters, and fragments so tokens never leak.
pub fn sanitize_browser_url(raw: &str) -> Option<BrowserPage> {
    let mut parsed = Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed
        .host_str()?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    Some(BrowserPage {
        host,
        url: parsed.to_string(),
    })
}

fn session_bus_present() -> bool {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| Path::new(&dir).join("bus").exists())
        .unwrap_or(false)
}

fn run_bounded<F>(total: Duration, fut: F) -> Option<BrowserPage>
where
    F: Future<Output = Option<BrowserPage>> + Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_err() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        return rt
            .block_on(async move { tokio::time::timeout(total, fut).await })
            .ok()
            .flatten();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let _ = std::thread::Builder::new()
        .name("browser-atspi-probe".into())
        .spawn(move || {
            let page = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
                .and_then(|rt| {
                    rt.block_on(async move { tokio::time::timeout(total, fut).await })
                        .ok()
                        .flatten()
                });
            let _ = tx.send(page);
        });
    rx.recv_timeout(total).ok().flatten()
}

async fn bounded<T, F>(deadline: Instant, per_call: Duration, fut: F) -> Option<T>
where
    F: Future<Output = T>,
{
    let remaining = deadline.checked_duration_since(Instant::now())?;
    if remaining.is_zero() {
        return None;
    }
    tokio::time::timeout(per_call.min(remaining), fut)
        .await
        .ok()
}

async fn query_atspi(raw: &RawWindow, per_call: Duration, total: Duration) -> Option<BrowserPage> {
    let deadline = Instant::now() + total;
    let bus = bounded(deadline, per_call, AccessibilityConnection::new())
        .await?
        .ok()?;
    let zbus = bus.connection().clone();
    let root = bounded(deadline, per_call, async {
        AccessibleProxy::builder(&zbus)
            .destination("org.a11y.atspi.Registry")
            .ok()?
            .path("/org/a11y/atspi/accessible/root")
            .ok()?
            .build()
            .await
            .ok()
    })
    .await
    .flatten()?;
    let apps = bounded(deadline, per_call, root.get_children())
        .await?
        .ok()?;

    let mut pid_matches = Vec::new();
    let mut name_matches = Vec::new();
    for app_ref in apps {
        if Instant::now() >= deadline {
            return None;
        }
        let Some(Ok(app)) = bounded(deadline, per_call, app_ref.into_accessible_proxy(&zbus)).await
        else {
            continue;
        };
        if let Some(pid) = raw.pid {
            if process_id(&zbus, &app, deadline, per_call).await == Some(pid) {
                pid_matches.push(app);
                continue;
            }
        }
        if let Some(Ok(name)) = bounded(deadline, per_call, app.name()).await {
            if is_browser_app(&name) {
                name_matches.push(app);
            }
        }
    }

    let candidates = if !pid_matches.is_empty() {
        pid_matches
    } else {
        name_matches
    };
    for app in candidates {
        if let Some(page) = find_document_url(&zbus, app, &raw.title, deadline, per_call).await {
            return Some(page);
        }
    }
    None
}

async fn process_id(
    zbus: &zbus::Connection,
    node: &AccessibleProxy<'_>,
    deadline: Instant,
    per_call: Duration,
) -> Option<u32> {
    let name = node.inner().destination().to_string();
    let unique: zbus::names::BusName<'_> = name.as_str().try_into().ok()?;
    let proxy = bounded(deadline, per_call, zbus::fdo::DBusProxy::new(zbus))
        .await?
        .ok()?;
    bounded(
        deadline,
        per_call,
        proxy.get_connection_unix_process_id(unique),
    )
    .await?
    .ok()
}

async fn find_document_url(
    zbus: &zbus::Connection,
    app: AccessibleProxy<'_>,
    window_title: &str,
    deadline: Instant,
    per_call: Duration,
) -> Option<BrowserPage> {
    let mut queue: VecDeque<(AccessibleProxy<'_>, usize)> = VecDeque::new();
    let frames = bounded(deadline, per_call, app.get_children())
        .await?
        .ok()?;
    let mut prioritized = Vec::new();
    let mut others = Vec::new();
    for child in frames {
        let Some(Ok(node)) = bounded(deadline, per_call, child.into_accessible_proxy(zbus)).await
        else {
            continue;
        };
        let states = bounded(deadline, per_call, node.get_state())
            .await
            .and_then(Result::ok)
            .unwrap_or_default();
        let name = bounded(deadline, per_call, node.name())
            .await
            .and_then(Result::ok)
            .unwrap_or_default();
        let active =
            states.contains(State::Active) || (!window_title.is_empty() && name == window_title);
        if active {
            prioritized.push(node);
        } else {
            others.push(node);
        }
    }
    for node in prioritized.into_iter().chain(others) {
        queue.push_back((node, 1));
    }

    let mut fallback: Option<BrowserPage> = None;
    let mut visited = 0usize;
    while let Some((node, depth)) = queue.pop_front() {
        if visited >= MAX_NODES || Instant::now() >= deadline {
            break;
        }
        visited += 1;
        let Some(Ok(role)) = bounded(deadline, per_call, node.get_role()).await else {
            continue;
        };
        if role == Role::DocumentWeb {
            let states = bounded(deadline, per_call, node.get_state())
                .await
                .and_then(Result::ok)
                .unwrap_or_default();
            if let Some(page) = read_document_url(zbus, &node, deadline, per_call).await {
                if states.contains(State::Showing) || states.contains(State::Visible) {
                    return Some(page);
                }
                if fallback.is_none() {
                    fallback = Some(page);
                }
            }
            // Never descend into document children (no page body or inputs).
            continue;
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        if let Some(Ok(children)) = bounded(deadline, per_call, node.get_children()).await {
            for child in children {
                if Instant::now() >= deadline {
                    break;
                }
                if let Some(Ok(proxy)) =
                    bounded(deadline, per_call, child.into_accessible_proxy(zbus)).await
                {
                    queue.push_back((proxy, depth + 1));
                }
            }
        }
    }
    fallback
}

async fn read_document_url(
    zbus: &zbus::Connection,
    node: &AccessibleProxy<'_>,
    deadline: Instant,
    per_call: Duration,
) -> Option<BrowserPage> {
    let dest = node.inner().destination().clone();
    let path = node.inner().path().clone();
    let doc = bounded(deadline, per_call, async {
        DocumentProxy::builder(zbus)
            .destination(dest)
            .ok()?
            .path(path)
            .ok()?
            .build()
            .await
            .ok()
    })
    .await
    .flatten()?;

    for attr in ["DocURL", "URI"] {
        if let Some(Ok(raw)) = bounded(deadline, per_call, doc.get_attribute_value(attr)).await {
            if let Some(page) = sanitize_browser_url(&raw) {
                return Some(page);
            }
        }
    }
    if let Some(Ok(attrs)) = bounded(deadline, per_call, doc.get_attributes()).await {
        for key in ["DocURL", "URI", "url"] {
            if let Some(raw) = attrs.get(key) {
                if let Some(page) = sanitize_browser_url(raw) {
                    return Some(page);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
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
}
