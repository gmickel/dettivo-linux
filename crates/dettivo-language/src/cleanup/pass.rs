//! The Polish pass with the tagger in it: the trimmed text goes to the
//! engine in batches of atoms, the answer is decoded here, and the
//! transforms the tagger does not cover (`fixGrammar`), the style and the
//! post-processors run over the result as they run over the rules'. Any
//! failure, from a detached engine to a late answer, runs the rules
//! instead, so Polish always produces text.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dettivo_core::config::polish_schema::{Style, Transform};

use super::{Atom, CleanupEngine, Heads, Hints, Rows, atomize, decode};
use crate::policy::EffectivePolicy;

/// The longest the tagger may take for one text, all batches together.
const TIMEOUT: Duration = Duration::from_secs(3);
/// The most atoms one request carries, so the answer stays well under the
/// engine protocol's header limit.
pub(crate) const BATCH: usize = 200;
/// The languages the tagger was trained on; any other is `auto`.
const LANGUAGES: [&str; 7] = ["en", "de", "fr", "es", "it", "pt", "nl"];

/// The tagger the daemon attached, with what it knows about the take.
#[derive(Clone, Copy)]
pub struct Cleanup<'a> {
    /// The engine.
    pub engine: &'a Arc<dyn CleanupEngine>,
    /// The speech provider that heard the take (`[speech] provider`).
    pub asr: &'a str,
    /// The take's language as recognized, or as configured.
    pub language: &'a str,
}

/// The Polish result and what produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Polished {
    /// The text.
    pub text: String,
    /// `cleanup:<model id>` when the tagger ran, `deterministic` when the
    /// rules did.
    pub model: String,
}

/// Polishes `input` under `policy`: the tagger when `cleanup` is given and
/// answers, the rules otherwise.
pub fn polish(input: &str, policy: &EffectivePolicy, cleanup: Option<&Cleanup<'_>>) -> Polished {
    polish_within(input, policy, cleanup, TIMEOUT)
}

/// `polish` with the tagger held to `budget` (at most the 3 s it gets on
/// its own), for a caller with its own deadline to keep, as Enhanced has.
pub fn polish_within(
    input: &str,
    policy: &EffectivePolicy,
    cleanup: Option<&Cleanup<'_>>,
    budget: Duration,
) -> Polished {
    let rules = || Polished {
        text: crate::enhanced::deterministic(input, policy),
        model: "deterministic".into(),
    };
    let heads = Heads {
        delete: policy.transforms.contains(&Transform::RemoveFillers),
        punctuate: policy.transforms.contains(&Transform::SmartPunctuation),
    };
    let Some(cleanup) = cleanup.filter(|_| heads.delete || heads.punctuate) else {
        return rules();
    };
    let style = match policy.style {
        Style::Casual | Style::VeryCasual => "casual",
        Style::AsDictated | Style::Formal => "prose",
    };
    let Some(cleaned) = clean(input.trim(), cleanup, heads, style, budget.min(TIMEOUT)) else {
        return rules();
    };
    let rest: BTreeSet<Transform> = policy
        .transforms
        .iter()
        .filter(|t| !matches!(t, Transform::RemoveFillers | Transform::SmartPunctuation))
        .copied()
        .collect();
    Polished {
        text: crate::polish::rewrite(&cleaned, &rest, &policy.post_processors, policy.style),
        model: format!("cleanup:{}", cleanup.engine.model()),
    }
}

fn clean(
    text: &str,
    cleanup: &Cleanup<'_>,
    heads: Heads,
    style: &str,
    budget: Duration,
) -> Option<String> {
    let atoms = atomize(text);
    if atoms.is_empty() || atoms[0].core.is_empty() {
        return None;
    }
    let pieces: Vec<String> = atoms
        .iter()
        .map(|a| format!("{}{}", a.core, a.trailing_punct()))
        .collect();
    let hints = Hints {
        asr: match cleanup.asr {
            "whisper" | "parakeet" | "qwen3" => cleanup.asr.to_string(),
            _ => "unknown".into(),
        },
        lang: language(cleanup.language).into(),
        style: style.into(),
    };
    let deadline = Instant::now() + budget;
    let mut rows: Option<Rows> = None;
    let mut config = None;
    for range in batches(&atoms) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let answer = if remaining.is_zero() {
            Err(format!("no answer within {budget:?}"))
        } else {
            cleanup
                .engine
                .tag(&pieces[range.clone()], &hints, remaining)
        };
        match answer {
            Ok((batch, cfg)) if batch.atoms() == range.len() => {
                match rows.as_mut() {
                    Some(all) => all.extend(batch),
                    None => rows = Some(batch),
                }
                config = Some(cfg);
            }
            Ok((batch, _)) => {
                tracing::warn!(
                    sent = range.len(),
                    got = batch.atoms(),
                    "the cleanup tagger answered for another number of words; Polish runs its rules"
                );
                return None;
            }
            Err(e) => {
                tracing::debug!(error = %e, "no cleanup tagger answer; Polish runs its rules");
                return None;
            }
        }
    }
    let lang = match hints.lang.as_str() {
        "auto" => "en",
        other => other,
    };
    let (rows, config) = (rows?, config?);
    decode(text, &rows, &config, heads, lang).map(|d| d.text)
}

/// The tagger's language for a recognized or configured one (`de-CH` is
/// `de`); `auto` for any other.
fn language(code: &str) -> &'static str {
    let primary = code
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    LANGUAGES
        .into_iter()
        .find(|l| *l == primary)
        .unwrap_or("auto")
}

/// Batches of at most [`BATCH`] atoms, each ending after a sentence end
/// when one falls in its second half.
fn batches(atoms: &[Atom]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < atoms.len() {
        let mut end = (start + BATCH).min(atoms.len());
        if end < atoms.len() {
            if let Some(cut) = (start + BATCH / 2..end)
                .rev()
                .find(|&i| atoms[i].has_terminal_punct())
            {
                end = cut + 1;
            }
        }
        out.push(start..end);
        start = end;
    }
    out
}

#[cfg(test)]
#[path = "pass_tests.rs"]
mod tests;
