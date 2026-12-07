//! Pure classification and stream-matching rules for [`super::call_detect`].

use std::collections::BTreeMap;
use std::time::Duration;

use super::call_detect::{DEFAULT_END_GRACE, KNOWN_TRIGGER, UNKNOWN_BROWSER_TRIGGER};

/// Configured auto-detection behaviour (`[meetings.auto] mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoMode {
    /// Disabled: never detect or auto-end calls.
    Off,
    /// Publish an offer (`meeting.call_detected`) for user confirmation.
    #[default]
    Offer,
    /// Start recording automatically once meeting disclosure is acknowledged
    /// (downgrades to `Offer` otherwise).
    Auto,
}

impl AutoMode {
    /// Wire and config spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Offer => "offer",
            Self::Auto => "auto",
        }
    }
}

/// Configuration snapshot passed into [`super::call_detect::CallDetector::tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallDetectConfig {
    /// Global mode (`off`, `offer`, `auto`).
    pub mode: AutoMode,
    /// How long the call app must remain off the mic before ending the meeting.
    pub end_grace: Duration,
    /// Per-app or per-host mode overrides (lowercased keys).
    pub apps: BTreeMap<String, AutoMode>,
}

impl Default for CallDetectConfig {
    fn default() -> Self {
        Self {
            mode: AutoMode::Offer,
            end_grace: DEFAULT_END_GRACE,
            apps: BTreeMap::new(),
        }
    }
}

/// One external application currently holding a microphone stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicActivity {
    /// Process id when reported by the audio server.
    pub pid: Option<u32>,
    /// Human-facing application name.
    pub app_name: String,
    /// Process executable name, empty when absent.
    pub binary: String,
    /// Active browser host matched to this specific browser window, when known.
    pub browser_host: Option<String>,
}

/// An active, undismissed call offer awaiting user action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveOffer {
    /// Unique identifier for `meetings.dismiss` / UI correlation.
    pub offer_id: String,
    /// Canonical app or host key (`zoom`, `meet.google.com`, `browser:chrome`).
    pub app_key: String,
    /// Display name shown to the user (`Zoom`, `Google Meet`, `Chrome`).
    pub app_name: String,
    /// Suggested meeting title (`Zoom call`, `Google Meet call`).
    pub inferred_title: String,
    /// Browser host when detected in a web browser.
    pub browser_host: Option<String>,
    /// True when `mode = "auto"` downgraded to an offer due to missing disclosure.
    pub downgraded_from_auto: bool,
}

/// Events produced by [`super::call_detect::CallDetector::tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallEvent {
    /// A call was detected and should be offered to the user.
    Offer(ActiveOffer),
    /// A call was detected in `auto` mode with disclosure already acknowledged.
    AutoStart {
        /// Canonical app or host key.
        app_key: String,
        /// Display name.
        app_name: String,
        /// Suggested meeting title.
        inferred_title: String,
        /// Browser host when detected in a web browser.
        browser_host: Option<String>,
    },
    /// An open offer expired because the call left the microphone.
    OfferExpired {
        /// The expired offer's id.
        offer_id: String,
        /// Display name of the app whose call ended.
        app_name: String,
    },
    /// The tracked meeting's call app left the microphone for `end_grace`.
    CallEnded {
        /// Active meeting id tracked by the detector.
        meeting_id: String,
        /// Canonical app key.
        app_key: String,
        /// Display name.
        app_name: String,
    },
}

/// How we match whether a call's underlying microphone stream is still present,
/// even after the user focuses a non-browser window.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum StreamMatch {
    Desktop(String),
    Browser(String),
    Custom(String),
}

#[derive(Debug, Clone)]
pub(crate) struct Classified {
    pub app_key: String,
    pub app_name: String,
    pub inferred_title: String,
    pub browser_host: Option<String>,
    pub stream: StreamMatch,
    pub trigger: Duration,
    pub mode: AutoMode,
    pub override_keys: Vec<String>,
    pub requires_override: bool,
}

pub(crate) fn is_self_activity(app: &MicActivity, self_pid: u32) -> bool {
    if app.pid == Some(self_pid) {
        return true;
    }
    let name = app.app_name.trim().to_ascii_lowercase();
    let bin = app.binary.trim().to_ascii_lowercase();
    name.starts_with("dettivo") || bin.starts_with("dettivo")
}

/// Returns true if `app` looks like a desktop web browser.
pub fn is_browser_activity(app: &MicActivity) -> bool {
    browser_slug(app).is_some()
}

/// Returns true if a focused window (`focused_app_id`, `focused_pid`) belongs
/// to the same browser as the mic-holding `app`, so another browser window
/// cannot supply a host for this call.
pub fn browser_matches_window(
    app: &MicActivity,
    focused_app_id: &str,
    focused_pid: Option<u32>,
) -> bool {
    let Some(mic_browser) = browser_slug(app) else {
        return false;
    };
    if let (Some(a), Some(b)) = (app.pid, focused_pid) {
        if a == b {
            return true;
        }
    }
    let focused_norm = focused_app_id.trim().to_ascii_lowercase();
    browser_slug_of(&focused_norm, &focused_norm) == Some(mic_browser)
}

pub(crate) fn browser_slug(app: &MicActivity) -> Option<&'static str> {
    let bin = app.binary.trim().to_ascii_lowercase();
    let name = app.app_name.trim().to_ascii_lowercase();
    browser_slug_of(&bin, &name)
}

fn browser_slug_of(bin: &str, name: &str) -> Option<&'static str> {
    const BROWSERS: &[(&str, &[&str])] = &[
        ("chromium", &["chromium"]),
        ("chrome", &["google-chrome", "chrome"]),
        ("brave", &["brave"]),
        ("firefox", &["firefox"]),
        ("librewolf", &["librewolf"]),
        ("zen", &["zen-browser", "zen"]),
        ("vivaldi", &["vivaldi"]),
        ("edge", &["msedge", "microsoft-edge"]),
        ("opera", &["opera"]),
        ("floorp", &["floorp"]),
        ("helium", &["helium"]),
        ("epiphany", &["epiphany"]),
    ];
    for (slug, tokens) in BROWSERS {
        if tokens
            .iter()
            .any(|t| token_matches(bin, t) || token_matches(name, t))
        {
            return Some(slug);
        }
    }
    None
}

pub(crate) fn known_desktop_app(app: &MicActivity) -> Option<(&'static str, &'static str)> {
    let bin = app.binary.trim().to_ascii_lowercase();
    let name = app.app_name.trim().to_ascii_lowercase();
    const APPS: &[(&str, &str, &[&str])] = &[
        ("zoom", "Zoom", &["zoom"]),
        ("teams", "Microsoft Teams", &["teams", "ms-teams"]),
        ("slack", "Slack", &["slack"]),
        ("discord", "Discord", &["discord", "vesktop", "armcord"]),
        ("tuple", "Tuple", &["tuple"]),
        ("signal", "Signal", &["signal-desktop", "signal"]),
        ("element", "Element", &["element-desktop", "element"]),
    ];
    for (slug, display, tokens) in APPS {
        if tokens
            .iter()
            .any(|t| token_matches(&bin, t) || token_matches(&name, t))
        {
            return Some((slug, display));
        }
    }
    None
}

pub(crate) fn known_web_host(host: &str) -> Option<(&'static str, &'static str)> {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h == "meet.google.com" {
        Some(("meet.google.com", "Google Meet"))
    } else if h == "teams.microsoft.com" || h == "teams.live.com" {
        Some(("teams.microsoft.com", "Microsoft Teams"))
    } else if h == "app.zoom.us" || h.ends_with(".zoom.us") || h == "zoom.us" {
        Some(("app.zoom.us", "Zoom"))
    } else if h == "gather.town" || h.ends_with(".gather.town") {
        Some(("gather.town", "Gather"))
    } else if h == "discord.com" || h.ends_with(".discord.com") {
        Some(("discord.com", "Discord"))
    } else {
        None
    }
}

fn token_matches(haystack: &str, needle: &str) -> bool {
    if haystack.is_empty() {
        return false;
    }
    if haystack == needle {
        return true;
    }
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|tok| tok == needle || tok.starts_with(&format!("{needle}-")))
}

pub(crate) fn stream_present(stream: &StreamMatch, external: &[&MicActivity]) -> bool {
    external.iter().any(|app| match stream {
        StreamMatch::Desktop(slug) => known_desktop_app(app).is_some_and(|(s, _)| s == slug),
        StreamMatch::Browser(slug) => browser_slug(app).is_some_and(|s| s == slug),
        StreamMatch::Custom(key) => {
            app.binary.trim().eq_ignore_ascii_case(key)
                || app.app_name.trim().eq_ignore_ascii_case(key)
        }
    })
}

pub(crate) fn stream_match_for_key(app_key: &str) -> StreamMatch {
    if let Some(slug) = app_key.strip_prefix("browser:") {
        StreamMatch::Browser(slug.to_string())
    } else if matches!(
        app_key,
        "zoom" | "teams" | "slack" | "discord" | "tuple" | "signal" | "element"
    ) {
        StreamMatch::Desktop(app_key.to_string())
    } else {
        StreamMatch::Custom(app_key.to_string())
    }
}

fn normalize_keys(keys: &[Option<&str>]) -> Vec<String> {
    let mut out = Vec::new();
    for key in keys.iter().flatten() {
        let norm = key.trim().to_ascii_lowercase();
        if !norm.is_empty() && !out.contains(&norm) {
            out.push(norm);
        }
    }
    out
}

fn lookup_override(config: &CallDetectConfig, keys: &[Option<&str>]) -> Option<AutoMode> {
    for key in keys.iter().flatten() {
        let norm = key.trim().to_ascii_lowercase();
        if norm.is_empty() {
            continue;
        }
        if let Some(mode) = config.apps.get(&norm) {
            return Some(*mode);
        }
    }
    None
}

pub(crate) fn lookup_override_owned(
    config: &CallDetectConfig,
    keys: &[String],
) -> Option<AutoMode> {
    for key in keys {
        if let Some(mode) = config.apps.get(key) {
            return Some(*mode);
        }
    }
    None
}

pub(crate) fn effective_mode_for_key(
    app_key: &str,
    browser_host: Option<&str>,
    stream: &StreamMatch,
    config: &CallDetectConfig,
) -> AutoMode {
    let stream_key = match stream {
        StreamMatch::Desktop(s) | StreamMatch::Browser(s) | StreamMatch::Custom(s) => s.as_str(),
    };
    lookup_override(config, &[browser_host, Some(app_key), Some(stream_key)]).unwrap_or(config.mode)
}

pub(crate) fn classify_activity(
    app: &MicActivity,
    fallback_browser_host: Option<&str>,
    config: &CallDetectConfig,
) -> Option<Classified> {
    let browser_host = app.browser_host.as_deref().or(fallback_browser_host);
    if let Some((slug, display)) = known_desktop_app(app) {
        let raw_keys = [
            Some(slug),
            Some(app.binary.as_str()),
            Some(app.app_name.as_str()),
        ];
        let mode = lookup_override(config, &raw_keys).unwrap_or(config.mode);
        if mode == AutoMode::Off {
            return None;
        }
        return Some(Classified {
            app_key: slug.to_string(),
            app_name: display.to_string(),
            inferred_title: format!("{display} call"),
            browser_host: None,
            stream: StreamMatch::Desktop(slug.to_string()),
            trigger: KNOWN_TRIGGER,
            mode,
            override_keys: normalize_keys(&raw_keys),
            requires_override: false,
        });
    }

    if let Some(browser) = browser_slug(app) {
        let clean_host = browser_host
            .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|h| !h.is_empty());
        if let Some(ref host) = clean_host {
            if let Some((canonical, display)) = known_web_host(host) {
                let raw_keys = [Some(host.as_str()), Some(canonical), Some(browser)];
                let mode = lookup_override(config, &raw_keys).unwrap_or(config.mode);
                if mode == AutoMode::Off {
                    return None;
                }
                return Some(Classified {
                    app_key: canonical.to_string(),
                    app_name: display.to_string(),
                    inferred_title: format!("{display} call"),
                    browser_host: Some(host.clone()),
                    stream: StreamMatch::Browser(browser.to_string()),
                    trigger: KNOWN_TRIGGER,
                    mode,
                    override_keys: normalize_keys(&raw_keys),
                    requires_override: false,
                });
            }
        }
        let raw_keys = [
            clean_host.as_deref(),
            Some(browser),
            Some(app.binary.as_str()),
        ];
        let mode = lookup_override(config, &raw_keys).unwrap_or(config.mode);
        if mode == AutoMode::Off {
            return None;
        }
        let override_keys = normalize_keys(&raw_keys);
        let display = clean_host
            .clone()
            .unwrap_or_else(|| capitalize_first(browser));
        return Some(Classified {
            app_key: format!("browser:{browser}"),
            app_name: display.clone(),
            inferred_title: format!("{display} call"),
            browser_host: clean_host,
            stream: StreamMatch::Browser(browser.to_string()),
            trigger: UNKNOWN_BROWSER_TRIGGER,
            mode,
            override_keys,
            requires_override: false,
        });
    }

    let raw_keys = [Some(app.binary.as_str()), Some(app.app_name.as_str())];
    let custom_mode = lookup_override(config, &raw_keys)?;
    if custom_mode == AutoMode::Off {
        return None;
    }
    let key = if !app.binary.trim().is_empty() {
        app.binary.trim().to_ascii_lowercase()
    } else {
        app.app_name.trim().to_ascii_lowercase()
    };
    let display = if !app.app_name.trim().is_empty() {
        app.app_name.trim().to_string()
    } else {
        capitalize_first(&key)
    };
    Some(Classified {
        app_key: key.clone(),
        app_name: display.clone(),
        inferred_title: format!("{display} call"),
        browser_host: None,
        stream: StreamMatch::Custom(key),
        trigger: KNOWN_TRIGGER,
        mode: custom_mode,
        override_keys: normalize_keys(&raw_keys),
        requires_override: true,
    })
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}
