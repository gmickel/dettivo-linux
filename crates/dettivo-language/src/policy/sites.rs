//! Per-website polish host parsing, glob matching, and built-in site presets.

use url::Url;

use super::AppProfile;
use crate::polish::{Preset, Style};

/// Extracts a sanitized lowercase host from a full `http`/`https` URL or a
/// bare host/host+path string using WHATWG URL parsing (matching `dettivo-insert`
/// on IDNA/punycode, IPv6 brackets, backslashes, userinfo, and query stripping).
pub fn extract_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = if trimmed.contains("://") {
        let u = Url::parse(trimmed).ok()?;
        if !matches!(u.scheme(), "http" | "https") {
            return None;
        }
        u
    } else if !trimmed.starts_with('[')
        && trimmed.split_once(':').is_some_and(|(lhs, rhs)| {
            !lhs.contains('.') && !rhs.chars().all(|c| c.is_ascii_digit())
        })
    {
        // Reject scheme-without-slashes forms (`about:blank`, `javascript:...`).
        return None;
    } else {
        Url::parse(&format!("http://{trimmed}")).ok()?
    };
    let host = parsed
        .host_str()?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(host)
}

/// Normalizes a `[polish] sites` key or `polish.sites.set` pattern: accepts
/// exact hosts (`mail.google.com`, `[::1]`) and `*` globs (`outlook.*`,
/// `*.slack.com`), stripping scheme/path/query if a full URL was supplied.
pub fn normalize_site_pattern(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let after_scheme = if let Some((scheme, rest)) = trimmed.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        rest
    } else {
        trimmed
    };
    let authority = after_scheme.split(['/', '\\', '?', '#']).next()?;
    if !authority.contains('*') {
        return extract_host(trimmed);
    }
    let host_port = authority.rsplit('@').next()?;
    let host = host_port
        .split(':')
        .next()?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty()
        || host.chars().all(|c| c == '*' || c == '.')
        || host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(host)
}

/// True when `host` matches `pattern` where `*` matches zero or more chars.
pub fn glob_match(pattern: &str, host: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = host.chars().collect();
    let (mut pi, mut si) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;
    while si < s.len() {
        if pi < p.len() && p[pi] == s[si] {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = si;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            si = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Matches `host_or_url` against user site profiles: exact match first, then
/// the glob with the most literal characters (ties broken lexically).
pub fn match_site_profile<'a>(
    host_or_url: &str,
    candidates: &'a [AppProfile],
) -> Option<&'a AppProfile> {
    let host = extract_host(host_or_url)?;
    if let Some(exact) = candidates
        .iter()
        .find(|p| normalize_site_pattern(&p.app_id).as_deref() == Some(host.as_str()))
    {
        return Some(exact);
    }
    let mut globs: Vec<(&AppProfile, usize, String)> = candidates
        .iter()
        .filter_map(|p| {
            let pat = normalize_site_pattern(&p.app_id)?;
            if !pat.contains('*') || !glob_match(&pat, &host) {
                return None;
            }
            let literal_len = pat.chars().filter(|&c| c != '*').count();
            Some((p, literal_len, pat))
        })
        .collect();
    globs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
    globs.first().map(|(p, _, _)| *p)
}

const BUILTIN_SITES: &[(&str, Preset, Option<Style>)] = &[
    // Email
    ("mail.google.com", Preset::Email, Some(Style::Formal)),
    ("outlook.*", Preset::Email, Some(Style::Formal)),
    ("mail.proton.me", Preset::Email, Some(Style::Formal)),
    ("mail.protonmail.com", Preset::Email, Some(Style::Formal)),
    ("fastmail.com", Preset::Email, Some(Style::Formal)),
    ("app.fastmail.com", Preset::Email, Some(Style::Formal)),
    ("mail.yahoo.com", Preset::Email, Some(Style::Formal)),
    ("mail.zoho.*", Preset::Email, Some(Style::Formal)),
    ("app.hey.com", Preset::Email, Some(Style::Formal)),
    ("mail.icloud.com", Preset::Email, Some(Style::Formal)),
    // Chat
    ("app.slack.com", Preset::Chat, Some(Style::Casual)),
    ("*.slack.com", Preset::Chat, Some(Style::Casual)),
    ("discord.com", Preset::Chat, Some(Style::Casual)),
    ("*.discord.com", Preset::Chat, Some(Style::Casual)),
    ("teams.microsoft.com", Preset::Chat, Some(Style::Casual)),
    ("teams.live.com", Preset::Chat, Some(Style::Casual)),
    ("web.whatsapp.com", Preset::Chat, Some(Style::Casual)),
    ("web.telegram.org", Preset::Chat, Some(Style::Casual)),
    ("chat.google.com", Preset::Chat, Some(Style::Casual)),
    ("app.element.io", Preset::Chat, Some(Style::Casual)),
    ("messages.google.com", Preset::Chat, Some(Style::Casual)),
    // Code
    ("github.com", Preset::Code, None),
    ("*.github.com", Preset::Code, None),
    ("gitlab.com", Preset::Code, None),
    ("*.gitlab.com", Preset::Code, None),
    ("linear.app", Preset::Code, None),
    ("bitbucket.org", Preset::Code, None),
    ("codeberg.org", Preset::Code, None),
    // Notes
    ("notion.so", Preset::Notes, None),
    ("www.notion.so", Preset::Notes, None),
    ("*.notion.so", Preset::Notes, None),
    ("docs.google.com", Preset::Notes, None),
    ("coda.io", Preset::Notes, None),
    ("roamresearch.com", Preset::Notes, None),
    ("keep.google.com", Preset::Notes, None),
];

/// Built-in site mapping: resolves well-known web apps to their preset and
/// style before falling back to browser app-id rules or `default_preset`.
pub fn default_site_mapping(host_or_url: &str) -> Option<(Preset, Option<Style>)> {
    let host = extract_host(host_or_url)?;
    if let Some((_, preset, style)) = BUILTIN_SITES
        .iter()
        .find(|(pat, _, _)| !pat.contains('*') && *pat == host)
    {
        return Some((*preset, *style));
    }
    BUILTIN_SITES
        .iter()
        .filter(|(pat, _, _)| pat.contains('*') && glob_match(pat, &host))
        .max_by_key(|(pat, _, _)| pat.chars().filter(|&c| c != '*').count())
        .map(|(_, preset, style)| (*preset, *style))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_host_matches_url_crate_on_idna_ipv6_and_backslashes() {
        assert_eq!(
            extract_host("https://user:pw@Mail.Google.com:443/mail/u/0/?token=abc#inbox"),
            Some("mail.google.com".into())
        );
        assert_eq!(
            extract_host("github.com/gmickel/dettivo-linux?tab=readme"),
            Some("github.com".into())
        );
        assert_eq!(
            extract_host(r"https://example.com\@github.com/"),
            Some("example.com".into())
        );
        assert_eq!(
            extract_host("https://bücher.example/"),
            Some("xn--bcher-kva.example".into())
        );
        let ipv6 = normalize_site_pattern("http://[::1]:3000").unwrap();
        assert_eq!(ipv6, "[::1]");
        assert_eq!(normalize_site_pattern(&ipv6).as_deref(), Some("[::1]"));
        assert_eq!(
            normalize_site_pattern("https://%65xample.com/?q=*").as_deref(),
            Some("example.com")
        );
        assert_eq!(extract_host("chrome://extensions"), None);
        assert_eq!(extract_host("about:blank"), None);
        assert_eq!(extract_host("file:///tmp/a.html"), None);
        assert_eq!(extract_host("javascript:void(0)"), None);
    }

    #[test]
    fn builtin_site_mappings_cover_mail_chat_code_and_notes() {
        assert_eq!(
            default_site_mapping("https://mail.google.com/mail/u/0/#inbox"),
            Some((Preset::Email, Some(Style::Formal)))
        );
        assert_eq!(
            default_site_mapping("https://outlook.office.com/mail/"),
            Some((Preset::Email, Some(Style::Formal)))
        );
        assert_eq!(
            default_site_mapping("app.slack.com"),
            Some((Preset::Chat, Some(Style::Casual)))
        );
        assert_eq!(
            default_site_mapping("discord.com"),
            Some((Preset::Chat, Some(Style::Casual)))
        );
        assert_eq!(
            default_site_mapping("github.com"),
            Some((Preset::Code, None))
        );
        assert_eq!(
            default_site_mapping("gitlab.com"),
            Some((Preset::Code, None))
        );
        assert_eq!(
            default_site_mapping("linear.app"),
            Some((Preset::Code, None))
        );
        assert_eq!(
            default_site_mapping("notion.so"),
            Some((Preset::Notes, None))
        );
        assert_eq!(
            default_site_mapping("docs.google.com"),
            Some((Preset::Notes, None))
        );
        assert_eq!(default_site_mapping("example.org"), None);
    }

    #[test]
    fn glob_matching_prefers_exact_then_most_specific() {
        let profiles = vec![
            AppProfile::new("*.google.com", Preset::Notes, None),
            AppProfile::new("mail.google.com", Preset::Email, None),
            AppProfile::new("*.mail.example.com", Preset::Chat, None),
            AppProfile::new("*.example.com", Preset::Generic, None),
        ];
        assert_eq!(
            match_site_profile("mail.google.com", &profiles).map(|p| p.preset),
            Some(Preset::Email)
        );
        assert_eq!(
            match_site_profile("drive.google.com", &profiles).map(|p| p.preset),
            Some(Preset::Notes)
        );
        assert_eq!(
            match_site_profile("eu.mail.example.com", &profiles).map(|p| p.preset),
            Some(Preset::Chat)
        );
        assert_eq!(match_site_profile("evilgoogle.com", &profiles), None);
    }
}
