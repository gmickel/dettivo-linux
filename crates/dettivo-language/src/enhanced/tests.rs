use super::*;
use crate::policy::{Backend, EffectivePolicy};
use crate::polish::{PostProcessor, Preset, Style, Transform};
use crate::provider::LocalProvider;
use crate::provider::mock::{MockProvider, Mode};
use std::collections::BTreeSet;

fn policy() -> EffectivePolicy {
    EffectivePolicy {
        preset: Preset::Generic,
        style: Style::AsDictated,
        transforms: Transform::ALL.into_iter().collect::<BTreeSet<_>>(),
        custom_rules: String::new(),
        backend: Backend::Mock {
            model: "mock-echo".into(),
        },
        post_processors: vec![PostProcessor::NormalizeSpokenLists],
        target_app_id: None,
        browser_host: None,
        app_class: None,
    }
}

fn fixture_provider(body: &str, input: &str) -> (tempfile::TempDir, MockProvider) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path()
            .join(format!("{}.txt", MockProvider::fixture_name(input))),
        body,
    )
    .unwrap();
    let provider = MockProvider::new(Mode::Fixture(dir.path().to_path_buf()));
    (dir, provider)
}

/// The Enhanced pass over `input` with the rules' Polish as its baseline.
fn enhance(input: &str, provider: &dyn LlmProvider, timeout: Duration) -> Rewrite {
    rewrite(
        input,
        deterministic(input, &policy()),
        &policy(),
        provider,
        &[],
        timeout,
    )
}

const LONG: &str = "um so we should probably rewrite the onboarding flow before the release lands";

#[test]
fn echo_inserts_the_polish_text_and_never_notices() {
    let provider = MockProvider::new(Mode::Echo);
    let out = enhance(LONG, &provider, Duration::from_secs(5));
    assert_eq!(out.notice, None);
    assert_eq!(out.text, deterministic(LONG, &policy()));
    assert_eq!(out.model, "deterministic");
}

#[test]
fn a_thinking_block_is_stripped_before_the_guard_sees_the_rewrite() {
    let (_dir, provider) = fixture_provider(
        "<think>weighing it up</think>So we should rewrite the onboarding flow before the release lands.",
        LONG,
    );
    let out = enhance(LONG, &provider, Duration::from_secs(5));
    assert_eq!(out.notice, None);
    assert_eq!(
        out.text,
        "So we should rewrite the onboarding flow before the release lands."
    );
    assert_eq!(out.model, format!("mock-fixture:{}", _dir.path().display()));
}

#[test]
fn a_rewrite_that_drops_a_path_is_rejected_and_falls_back() {
    let input =
        "the quarterly report lives at docs/reports/q3.md and marketing needs it by tomorrow";
    let (_dir, provider) = fixture_provider(
        "The quarterly report lives in the repository and marketing needs it by tomorrow.",
        input,
    );
    let out = enhance(input, &provider, Duration::from_secs(5));
    assert_eq!(
        out.notice.map(|n| n.kind),
        Some(NoticeKind::GuardRejected),
        "a rewrite that drops the path must not be inserted"
    );
}

#[test]
fn a_provider_timeout_falls_back_with_provider_unavailable() {
    let (_dir, provider) = fixture_provider("__TIMEOUT__", LONG);
    let out = enhance(LONG, &provider, Duration::from_secs(5));
    let notice = out.notice.expect("a timeout is noticed");
    assert_eq!(notice.kind, NoticeKind::ProviderUnavailable);
    assert_eq!(out.text, deterministic(LONG, &policy()));
}

#[test]
fn an_unavailable_provider_inserts_the_polish_text_with_the_notice() {
    let detached = LocalProvider::detached();
    let out = enhance(LONG, &detached, Duration::from_secs(5));
    assert_eq!(
        out.notice.map(|n| n.kind),
        Some(NoticeKind::ProviderUnavailable)
    );
    assert!(!detached.probe().available);
    assert!(detached.probe().detail.contains("not attached"));
}

/// A model that never ends its turn: it is asked within the output
/// budget and its answer stops there, as the engine stops at
/// `max_tokens`.
struct Runaway(std::sync::Mutex<Vec<Option<u32>>>);

impl LlmProvider for Runaway {
    fn name(&self) -> &'static str {
        "local"
    }
    fn model(&self) -> String {
        "runaway".into()
    }
    fn probe(&self) -> crate::provider::Availability {
        crate::provider::Availability::up("runaway")
    }
    fn rewrite(
        &self,
        request: &RewriteRequest,
        timeout: Duration,
    ) -> Result<String, ProviderError> {
        self.answer(request, timeout).map(|a| a.text)
    }
    fn answer(
        &self,
        request: &RewriteRequest,
        _timeout: Duration,
    ) -> Result<crate::provider::Answer, ProviderError> {
        self.0.lock().unwrap().push(request.max_tokens);
        let budget = request.max_tokens.unwrap_or(1024) as usize;
        Ok(crate::provider::Answer {
            text: format!(
                "{} {}",
                prompt::OUTPUT_BEGIN,
                "and again ".repeat(budget / 2)
            ),
            finish: Finish::Length,
        })
    }
}

#[test]
fn a_runaway_generation_stops_at_the_budget_and_falls_back() {
    let provider = Runaway(Default::default());
    let out = enhance(LONG, &provider, Duration::from_secs(5));
    assert_eq!(
        provider.0.lock().unwrap().as_slice(),
        &[Some(guard::output_budget(LONG))],
        "asked once, within 1.5x the input's tokens plus 32 and the markers"
    );
    assert_eq!(out.text, deterministic(LONG, &policy()));
    assert_eq!(out.attempts, 1, "a runaway gets no repair pass");
    assert_eq!(
        out.notice,
        Some(Notice::new(
            NoticeKind::GuardRejected,
            "the rewrite ran past its output budget"
        ))
    );
}

#[test]
fn a_rewrite_that_drops_a_meaningful_word_inserts_the_draft() {
    let input = "um we should not ship the release on friday";
    let draft = deterministic(input, &policy());
    assert_eq!(draft, "We should not ship the release on friday.");
    let (_dir, provider) = fixture_provider("We should ship the release on Friday.", input);
    let out = enhance(input, &provider, Duration::from_secs(5));
    assert_eq!(out.text, draft);
    assert_eq!(out.model, "deterministic");
    assert_eq!(out.attempts, 1);
}

/// The draft goes in at once even when Polish changed nothing, so a
/// dropped word never costs a repair pass.
#[test]
fn a_dropped_word_inserts_the_draft_at_once_when_it_equals_the_dictation() {
    let input = "We should not ship the release on Friday.";
    assert_eq!(deterministic(input, &policy()), input);
    let (_dir, provider) = fixture_provider("We should ship the release on Friday.", input);
    let out = enhance(input, &provider, Duration::from_secs(5));
    assert_eq!(out.text, input);
    assert_eq!(out.notice, None);
    assert_eq!(out.attempts, 1);
}

/// A deletion that drops a protected number is still a short deletion
/// (PR #57 review): the draft goes in without a repair pass.
#[test]
fn a_dropped_number_inserts_the_draft_at_once() {
    let input = "We should run 42 tests before shipping the release on Friday.";
    assert_eq!(deterministic(input, &policy()), input);
    let (_dir, provider) = fixture_provider(
        "We should run tests before shipping the release on Friday.",
        input,
    );
    let out = enhance(input, &provider, Duration::from_secs(5));
    assert_eq!(out.text, input);
    assert_eq!(out.notice, None);
    assert_eq!(out.attempts, 1);
}

#[test]
fn a_zero_budget_never_asks_the_provider() {
    let provider = MockProvider::new(Mode::Echo);
    let out = enhance(LONG, &provider, Duration::ZERO);
    assert_eq!(out.attempts, 0);
    assert_eq!(
        out.notice.map(|n| n.kind),
        Some(NoticeKind::ProviderUnavailable)
    );
}
