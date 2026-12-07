use super::*;
use crate::enhanced::NoticeKind;
use dettivo_core::config::polish_schema::Polish;

fn settings<'a>(rules: &'a RulesConfig, llm: &'a Llm) -> Settings<'a> {
    Settings {
        replacements: &[],
        spoken_punctuation: true,
        protect_tokens: true,
        vocabulary: &[],
        rules,
        llm,
        local: None,
        cleanup: None,
    }
}

/// dictation/F15: the rewrite budget starts before the provider is
/// probed; a probe that eats it leaves no time for the model, and the
/// pass falls back instead of running past `[llm] timeout_ms`.
#[test]
fn the_budget_covers_provider_resolution() {
    use crate::provider::local::LocalEngine;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct SlowProbe(AtomicUsize);
    impl LocalEngine for SlowProbe {
        fn model(&self) -> String {
            "fake".into()
        }
        fn probe(&self) -> crate::provider::Availability {
            std::thread::sleep(Duration::from_millis(60));
            crate::provider::Availability::up("fake")
        }
        fn generate(
            &self,
            _: &crate::provider::RewriteRequest,
            _: Duration,
        ) -> Result<crate::provider::Answer, crate::provider::ProviderError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(crate::provider::Answer::unknown(
                "Rewritten by the model.".into(),
            ))
        }
    }
    let rules = RulesConfig::from_config(&Polish::default());
    let llm = Llm {
        provider: dettivo_core::config::llm_schema::LlmProviderChoice::Auto,
        timeout_ms: 20,
        ..Llm::default()
    };
    let engine: Arc<dyn LocalEngine> = Arc::new(SlowProbe(AtomicUsize::new(0)));
    let mut settings = settings(&rules, &llm);
    settings.local = Some(&engine);
    let out = run(
        Mode::Enhanced,
        "so we should um ship the thing tomorrow and tell the team",
        None,
        &settings,
    );
    assert_eq!(
        out.notice.as_ref().map(|n| n.kind),
        Some(NoticeKind::ProviderUnavailable),
        "{out:?}"
    );
    assert_eq!(out.text, out.polished, "the deterministic result stands");
}

/// R1: each protected token class comes back byte-identical through
/// `raw` and `deterministic_polish`; a change names the token.
#[test]
fn protected_tokens_survive_raw_and_deterministic_polish() {
    let rules = RulesConfig::from_config(&Polish::default());
    let llm = Llm::default();
    let settings = settings(&rules, &llm);
    let tokens = [
        "index.ts",
        "src/app/index.ts",
        "https://example.com/docs",
        "gordon@mickel.tech",
        "v1.2.3",
        "foo.bar()",
        "std::io::Error",
        "`cargo build`",
    ];
    for token in tokens {
        let input = format!("um open {token} period then run it");
        for mode in [Mode::Raw, Mode::DeterministicPolish] {
            let out = run(mode, &input, None, &settings);
            assert!(
                out.text.contains(token),
                "{token} changed bytes under {}: {}",
                mode.as_str(),
                out.text
            );
        }
        let polished = run(Mode::DeterministicPolish, &input, None, &settings);
        assert_eq!(
            polished.text,
            format!("Open {token}. Then run it."),
            "{token}"
        );
    }
}

/// A custom preset's model override reaches the request itself, and a
/// provider that cannot switch models keeps the policy on the model
/// that answers.
#[test]
fn a_preset_model_override_is_the_model_the_request_carries() {
    use crate::provider::testing::MockServer;
    use dettivo_core::config::polish_schema::{AppEntry, LlmProviderChoice, PresetEntry};
    let server = MockServer::start(vec![(
        "/v1/chat/completions".into(),
        200,
        r#"{"choices":[{"message":{"role":"assistant","content":"We should rewrite the onboarding flow before the release lands."}}]}"#.into(),
    )]);
    let mut polish = Polish::default();
    polish.presets.insert(
        "fast".into(),
        PresetEntry {
            base: crate::polish::Preset::Generic,
            style: crate::polish::Style::AsDictated,
            transforms: None,
            custom_rules: String::new(),
            post_processors: None,
            model: Some("special".into()),
        },
    );
    polish.apps.insert(
        "org.example.App".into(),
        AppEntry {
            preset: crate::polish::Preset::Generic,
            style: None,
            post_processors: None,
            custom_preset: Some("fast".into()),
        },
    );
    let rules = RulesConfig::from_config(&polish);
    let llm = Llm {
        provider: LlmProviderChoice::OpenaiCompatible,
        endpoint_url: server.url(),
        endpoint_model: "base".into(),
        ..Llm::default()
    };
    let endpoint_settings = settings(&rules, &llm);
    let input = "um so we should rewrite the onboarding flow before the release lands";
    let out = run(
        Mode::Enhanced,
        input,
        Some("org.example.App"),
        &endpoint_settings,
    );
    match &out.policy.backend {
        Backend::OpenaiCompatible { model, .. } => assert_eq!(model, "special"),
        other => panic!("{other:?}"),
    }
    let (_, body) = server.requests().pop().expect("the endpoint was asked");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["model"], "special", "the request carries the override");

    // The local engine is bound to its catalogue model: the override
    // does not apply and the policy says which model answers.
    struct Fixed;
    impl crate::provider::LocalEngine for Fixed {
        fn model(&self) -> String {
            "qwen3-4b".into()
        }
        fn probe(&self) -> crate::provider::Availability {
            crate::provider::Availability::up("attached")
        }
        fn generate(
            &self,
            _request: &crate::provider::RewriteRequest,
            _timeout: Duration,
        ) -> Result<crate::provider::Answer, crate::provider::ProviderError> {
            Ok(crate::provider::Answer::unknown(
                "We should rewrite the onboarding flow before the release lands.".into(),
            ))
        }
    }
    let local: std::sync::Arc<dyn crate::provider::LocalEngine> = std::sync::Arc::new(Fixed);
    let llm = Llm {
        provider: LlmProviderChoice::Local,
        ..Llm::default()
    };
    let local_settings = Settings {
        local: Some(&local),
        cleanup: None,
        ..settings(&rules, &llm)
    };
    let out = run(
        Mode::Enhanced,
        input,
        Some("org.example.App"),
        &local_settings,
    );
    assert_eq!(
        out.policy.backend,
        Backend::Local {
            model: "qwen3-4b".into()
        },
        "the policy names the model that answered"
    );
}
