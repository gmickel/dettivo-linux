//! `[insert] submit_apps` (ADR 0107): the Return a dictation sends after
//! its text lands in a chat or agent prompt. The daemon decides when; this
//! module says which app ids match and presses the key, only into the
//! window the text went to and through a keystroke backend that reaches
//! it, under the same one-at-a-time lock as an insertion.

use super::Service;
use crate::backend::{self, Ctx};
use crate::chain::{self, Guards, Refusal, TargetFacts};
use crate::delivery::{self, Origin};
use crate::settings::Settings;

/// True when `app_id` is one of `patterns`: the same id in any ASCII
/// case, or for a pattern ending in `*` an id that starts with the rest.
pub fn matches(patterns: &[String], app_id: &str) -> bool {
    let app_id = app_id.to_ascii_lowercase();
    !app_id.is_empty()
        && patterns.iter().any(|p| {
            let p = p.trim().to_ascii_lowercase();
            match p.strip_suffix('*') {
                Some(prefix) => app_id.starts_with(prefix),
                None => !p.is_empty() && p == app_id,
            }
        })
}

impl Service {
    /// Presses Return in the window `guards` name: refused with the reason
    /// when the focus is elsewhere, the target is Dettivo's own, or no
    /// keystroke backend reaches it. The backend's name on success.
    pub fn press_return(
        &self,
        settings: &Settings,
        guards: &Guards<'_>,
    ) -> Result<&'static str, String> {
        let _one_at_a_time = self.insert_lock.lock().unwrap_or_else(|p| p.into_inner());
        let session = self.session();
        let probed = self.probe(&session, settings);
        let target = probed.target.as_ref();
        if guards.is_empty() || target.is_none() {
            return Err("the window cannot be verified".into());
        }
        chain::check_guards(guards, target, probed.window.as_deref()).map_err(|r| match r {
            Refusal::Conflict(m) => m,
            other => format!("{other:?}"),
        })?;
        if target.is_some_and(|t| t.is_dettivo) {
            return Err("target_is_self".into());
        }
        let backends = backend::for_session(&session);
        let candidates = self.candidates(&backends, &session);
        let sender = chain::keystroke_sender(&candidates, TargetFacts::of(target))
            .ok_or_else(|| "no keystroke backend reaches the window".to_string())?;
        let origin = Origin::of(target, probed.window.as_deref());
        let recheck = || {
            let now = self.probe(&session, settings);
            delivery::moved(
                origin.as_ref(),
                Origin::of(now.target.as_ref(), now.window.as_deref()).as_ref(),
            )
        };
        let app_id = target.map(|t| t.app_id.clone()).unwrap_or_default();
        let ctx = Ctx {
            session: &session,
            settings,
            app_id: &app_id,
            keystroke: Some(sender),
            recheck: Some(&recheck),
        };
        sender
            .insert("\n", &ctx)
            .map(|_| sender.name())
            .map_err(|e| e.reason().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{scripted_service, window};
    use super::*;

    fn apps(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_app_id_matches_exactly_or_by_a_trailing_glob() {
        let list = apps(&["com.mitchellh.ghostty", "cursor*", " Slack "]);
        assert!(matches(&list, "com.mitchellh.ghostty"));
        assert!(matches(&list, "COM.mitchellh.Ghostty"));
        assert!(matches(&list, "cursor"));
        assert!(matches(&list, "cursor-url-handler"));
        assert!(matches(&list, "slack"));
        assert!(!matches(&list, "com.mitchellh.ghostty.extra"));
        assert!(!matches(&list, "foot"));
        assert!(!matches(&list, ""));
        assert!(!matches(&[], "foot"));
        assert!(
            !matches(&apps(&[""]), "foot"),
            "an empty pattern matches nothing"
        );
        assert!(matches(&apps(&["*"]), "foot"), "a lone * matches every app");
    }

    fn guards<'a>(window: &'a str) -> Guards<'a> {
        Guards {
            app_id: Some("foot"),
            pid: Some("42"),
            window: Some(window),
        }
    }

    #[test]
    fn return_goes_only_to_the_window_the_text_went_to() {
        let settings = Settings::default();
        // The mock types "\n" as one more line: an empty line is a Return.
        let (service, file, _dir) =
            scripted_service(vec![window("foot", 42, "0x1"), window("foot", 42, "0x1")]);
        assert_eq!(service.press_return(&settings, &guards("0x1")), Ok("mock"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "\n\n");

        let (service, file, _dir) = scripted_service(vec![window("foot", 42, "0x2")]);
        assert_eq!(
            service.press_return(&settings, &guards("0x1")),
            Err("Frontmost window mismatch".into())
        );
        assert!(!file.exists(), "no Return in another window");

        let (service, file, _dir) =
            scripted_service(vec![window("foot", 42, "0x1"), window("kitty", 7, "0x9")]);
        assert_eq!(
            service.press_return(&settings, &guards("0x1")),
            Err("focus moved to kitty".into())
        );
        assert!(!file.exists(), "the focus left before the key");

        let (service, _file, _dir) = scripted_service(vec![None]);
        assert!(service.press_return(&settings, &guards("0x1")).is_err());
        let (service, _file, _dir) = scripted_service(vec![window("foot", 42, "0x1")]);
        assert!(service.press_return(&settings, &Guards::default()).is_err());
    }
}
