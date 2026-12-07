//! The cleanup tagger's payloads (ADR 0110): `tag` sends the atoms of a
//! dictation, each word with the punctuation glued to it, and the engine
//! answers the tagger's scores at each atom's first token. Re-exported
//! from `messages`.

use serde::{Deserialize, Serialize};

/// `tag`: one batch of atoms with what the tagger is told about the take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagParams {
    /// Each atom's core with its glued punctuation, in order.
    pub pieces: Vec<String>,
    /// The speech engine that heard the take: `whisper`, `parakeet`,
    /// `qwen3` or `unknown`.
    #[serde(default = "unknown")]
    pub asr: String,
    /// `en`, `de`, `fr`, `es`, `it`, `pt`, `nl` or `auto`.
    #[serde(default = "auto")]
    pub lang: String,
    /// `prose` or `casual`.
    #[serde(default = "prose")]
    pub style: String,
}

fn unknown() -> String {
    "unknown".into()
}

fn auto() -> String {
    "auto".into()
}

fn prose() -> String {
    "prose".into()
}

/// `tag` result: per atom, in order, 15 action scores, the 64-wide left
/// and right punctuation projections, 4 case and 11 written-form scores.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagResult {
    /// 158 values per atom, atom-major.
    pub rows: Vec<f32>,
}
