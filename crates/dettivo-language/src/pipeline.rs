//! The mode step (FR-M1 to FR-M3): what a dictation's text goes through
//! between the engine and the insertion. Every mode starts at the raw
//! layer; `deterministic_polish` adds the Polish pass under the resolved
//! policy; `enhanced` asks the provider layer for a rewrite and keeps the
//! Polish result when it cannot have one. The session runs this on a
//! finished take and `polish.test` runs it on a sample, so both answer
//! with the same text, the same notice and the same policy hash.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dettivo_core::config::polish_schema::Llm;

use crate::cleanup::{self, Cleanup, Polished};
use crate::enhanced::{self, Notice};
use crate::policy::{Backend, Context, EffectivePolicy, RulesConfig, resolve};
use crate::provider::{self, LlmProvider, LocalEngine};
use crate::raw;

/// Which layers a dictation runs through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The raw layer only.
    Raw,
    /// The raw layer and the deterministic Polish pass.
    DeterministicPolish,
    /// The Polish pass, then a model rewrite when one can be had.
    Enhanced,
}

impl Mode {
    /// The identifier on the wire; `polish` is the contract's alias for
    /// `deterministic_polish`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::DeterministicPolish => "deterministic_polish",
            Self::Enhanced => "enhanced",
        }
    }

    /// The mode an identifier names, or `None`.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "raw" => Some(Self::Raw),
            "polish" | "deterministic_polish" => Some(Self::DeterministicPolish),
            "enhanced" => Some(Self::Enhanced),
            _ => None,
        }
    }

    /// The valid spellings, for an error message.
    pub fn names() -> &'static str {
        "raw, polish, deterministic_polish, enhanced"
    }
}

/// Everything the mode step reads: the raw layer's settings, the words
/// the prompt is primed with, the `[polish]` rules and the `[llm]`
/// section.
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    /// The replacement pairs the raw layer applies.
    pub replacements: &'a [(String, String)],
    /// Whether spoken punctuation becomes marks.
    pub spoken_punctuation: bool,
    /// Whether file names, paths, URLs, addresses, versions and dotted
    /// identifiers are kept byte-identical through the raw layer.
    pub protect_tokens: bool,
    /// The vocabulary the Enhanced prompt is primed with, aliases included.
    pub vocabulary: &'a [dettivo_core::config::vocabulary_schema::VocabularyEntry],
    /// The `[polish]` rules in force.
    pub rules: &'a RulesConfig,
    /// The `[llm]` section in force.
    pub llm: &'a Llm,
    /// The daemon's local engine, when it attached one (ADR 0026).
    pub local: Option<&'a Arc<dyn LocalEngine>>,
    /// The daemon's cleanup tagger with the take's speech engine and
    /// language, when it attached one; Polish runs its rules without it
    /// (ADR 0110).
    pub cleanup: Option<Cleanup<'a>>,
}

impl std::fmt::Debug for Settings<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("replacements", &self.replacements.len())
            .field("spoken_punctuation", &self.spoken_punctuation)
            .field("protect_tokens", &self.protect_tokens)
            .field("vocabulary", &self.vocabulary.len())
            .field("llm", &self.llm.provider)
            .field("local", &self.local.is_some())
            .field("cleanup", &self.cleanup.is_some())
            .finish()
    }
}

/// What the mode step produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The text after the raw layer.
    pub raw: String,
    /// The text after the deterministic Polish pass; the raw text under
    /// the `raw` mode.
    pub polished: String,
    /// The model's rewrite, when one was inserted.
    pub enhanced: Option<String>,
    /// What is inserted.
    pub text: String,
    /// Why the deterministic result was used instead of a rewrite.
    pub notice: Option<Notice>,
    /// The policy this ran under.
    pub policy: EffectivePolicy,
    /// Its hash, for the completion event, the history item and the logs.
    pub policy_hash: String,
    /// The model that answered, or `deterministic`.
    pub model: String,
}

/// The backend a provider stands for, as the policy freezes it.
pub fn backend_of(provider: Option<&dyn LlmProvider>, llm: &Llm) -> Backend {
    let Some(provider) = provider else {
        return Backend::Disabled;
    };
    let model = provider.model();
    match provider.name() {
        "ollama" => Backend::Ollama {
            endpoint: provider::canonicalize(&llm.ollama_url)
                .unwrap_or_else(|_| llm.ollama_url.clone()),
            model,
        },
        "openai_compatible" => Backend::OpenaiCompatible {
            endpoint: provider::canonicalize(&llm.endpoint_url)
                .unwrap_or_else(|_| llm.endpoint_url.clone()),
            model,
        },
        "local" => Backend::Local { model },
        _ => Backend::Mock { model },
    }
}

/// The provider asked for the model the effective policy names (a custom
/// preset's override), so the request carries what the policy hash
/// describes; a provider bound to one model keeps it, and the policy is
/// set back to that model so the two never disagree.
fn bind_model(
    provider: Option<Box<dyn LlmProvider>>,
    mut policy: EffectivePolicy,
    llm: &Llm,
) -> (Option<Box<dyn LlmProvider>>, EffectivePolicy) {
    let Some(provider) = provider else {
        return (None, policy);
    };
    let wanted = policy.backend.model_name();
    if wanted == provider.model() {
        return (Some(provider), policy);
    }
    match provider.with_model(&wanted) {
        Some(bound) => (Some(bound), policy),
        None => {
            tracing::warn!(
                provider = provider.name(),
                model = %provider.model(),
                wanted = %wanted,
                "the provider is bound to its model; the preset's model override does not apply"
            );
            policy.backend = backend_of(Some(provider.as_ref()), llm);
            (Some(provider), policy)
        }
    }
}

/// Runs `engine_text` through the layers `mode` asks for.
pub fn run(
    mode: Mode,
    engine_text: &str,
    app_id: Option<&str>,
    settings: &Settings<'_>,
) -> Outcome {
    run_for_site(mode, engine_text, app_id, None, settings)
}

/// Runs `engine_text` through the layers `mode` asks for, resolving site rules
/// for `browser_host` (a host or URL) ahead of `app_id`.
pub fn run_for_site(
    mode: Mode,
    engine_text: &str,
    app_id: Option<&str>,
    browser_host: Option<&str>,
    settings: &Settings<'_>,
) -> Outcome {
    let raw_text = raw::apply(
        engine_text,
        settings.replacements,
        settings.spoken_punctuation,
        settings.protect_tokens,
    );
    // The budget starts before the provider is looked for: probing and
    // credential lookup spend the same `[llm] timeout_ms` as the rewrite.
    let deadline = Instant::now() + Duration::from_millis(settings.llm.timeout_ms.max(1));
    let provider = (mode == Mode::Enhanced)
        .then(|| provider::resolve(settings.llm, settings.local))
        .flatten();
    let backend = backend_of(provider.as_deref(), settings.llm);
    let policy = resolve(
        settings.rules,
        &backend,
        &Context {
            app_id,
            browser_host,
            app_class: None,
            raw_transcript: Some(&raw_text),
        },
    );
    let (provider, policy) = bind_model(provider, policy, settings.llm);
    let policy_hash = policy.config_hash();
    if mode == Mode::Raw {
        return Outcome {
            polished: raw_text.clone(),
            enhanced: None,
            text: raw_text.clone(),
            raw: raw_text,
            notice: None,
            policy,
            policy_hash,
            model: "raw".into(),
        };
    }
    let Polished {
        text: polished,
        model: polish_model,
    } = if mode == Mode::Enhanced {
        // The tagger gets at most a quarter of `[llm] timeout_ms`, so the
        // rewrite keeps the rest; a late tagger leaves the rules' baseline.
        let budget = deadline.saturating_duration_since(Instant::now()) / 4;
        cleanup::polish_within(&raw_text, &policy, settings.cleanup.as_ref(), budget)
    } else {
        cleanup::polish(&raw_text, &policy, settings.cleanup.as_ref())
    };
    if mode == Mode::DeterministicPolish {
        return Outcome {
            raw: raw_text,
            text: polished.clone(),
            polished,
            enhanced: None,
            notice: None,
            policy,
            policy_hash,
            model: polish_model,
        };
    }
    let Some(provider) = provider else {
        return Outcome {
            raw: raw_text,
            text: polished.clone(),
            polished,
            enhanced: None,
            notice: Some(Notice::new(
                enhanced::NoticeKind::ProviderUnavailable,
                "no language model provider is available; see [llm] in config.toml",
            )),
            policy,
            policy_hash,
            model: polish_model,
        };
    };
    let rewrite = enhanced::rewrite(
        &raw_text,
        polished.clone(),
        &policy,
        provider.as_ref(),
        settings.vocabulary,
        deadline.saturating_duration_since(Instant::now()),
    );
    let used_model = rewrite.notice.is_none() && rewrite.text != polished;
    Outcome {
        raw: raw_text,
        enhanced: used_model.then(|| rewrite.text.clone()),
        text: rewrite.text,
        polished,
        notice: rewrite.notice,
        policy,
        policy_hash,
        model: if rewrite.model == "deterministic" {
            polish_model
        } else {
            rewrite.model
        },
    }
}

#[cfg(test)]
#[path = "pipeline_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pipeline_extra_tests.rs"]
mod extra_tests;
