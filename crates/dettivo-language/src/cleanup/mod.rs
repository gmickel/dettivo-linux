//! The neural cleanup pass inside Polish (ADR 0110): a small tagger
//! marks each word of the dictation to keep or delete (fillers, openers,
//! restarts, self-corrections), how to punctuate after it, how to case it
//! and whether it starts a number, unit, address or URL to write out.
//! The tagger runs in its own engine process; this module holds what runs
//! here, all of it deterministic: the lossless atomizer, the constrained
//! CRF decode, the safety kernel that keeps every negation and protected
//! token, the confidence gates, the written-form grammar and the text
//! rebuild. Polish falls back to its rules whenever the engine is not
//! attached, not installed, not downloaded, or does not answer in time.

mod atoms;
mod heads;
mod itn;
mod kernel;
mod labels;
mod pass;
mod reconstruct;
mod viterbi;

use std::sync::Arc;
use std::time::Duration;

pub use atoms::{Atom, atomize, is_protected_core};
pub use kernel::{is_cue_only_negation, is_strict_negation};
pub use labels::{ROW, RuntimeConfig};
pub use pass::{Cleanup, Polished, polish, polish_within};

use labels::{ACTION, CASE, PROJ};

/// The penalty for leaving `KEEP`, so an uncertain atom stays.
const KEEP_BIAS: f64 = 0.35;

/// What the engine answers for a batch of atoms: [`ROW`] values per atom
/// (15 action scores, the 64-wide left and right punctuation projections,
/// 4 case and 11 written-form scores), read at each atom's first token.
#[derive(Debug, Clone, PartialEq)]
pub struct Rows {
    data: Vec<f32>,
}

impl Rows {
    /// Rows from the flat values; `None` unless they fill whole rows.
    pub fn new(data: Vec<f32>) -> Option<Self> {
        (data.len() % ROW == 0).then_some(Self { data })
    }

    /// The atoms covered.
    pub fn atoms(&self) -> usize {
        self.data.len() / ROW
    }

    /// The rows of another batch appended after these.
    pub fn extend(&mut self, other: Rows) {
        self.data.extend(other.data);
    }

    fn slice(&self, atom: usize, from: usize, len: usize) -> &[f32] {
        let at = atom * ROW + from;
        &self.data[at..at + len]
    }

    fn action(&self, atom: usize) -> [f64; 15] {
        let mut out = [0.0; 15];
        for (o, v) in out.iter_mut().zip(self.slice(atom, 0, ACTION.len())) {
            *o = f64::from(*v);
        }
        out
    }

    fn left(&self, atom: usize) -> &[f32] {
        self.slice(atom, ACTION.len(), PROJ)
    }

    fn right(&self, atom: usize) -> &[f32] {
        self.slice(atom, ACTION.len() + PROJ, PROJ)
    }

    fn case(&self, atom: usize) -> &[f32] {
        self.slice(atom, ACTION.len() + 2 * PROJ, CASE.len())
    }

    fn itn(&self, atom: usize) -> &[f32] {
        self.slice(
            atom,
            ACTION.len() + 2 * PROJ + CASE.len(),
            ROW - ACTION.len() - 2 * PROJ - CASE.len(),
        )
    }
}

/// What the tagger is told about the take: the speech engine that heard
/// it (`whisper`, `parakeet`, `unknown`), its language (`en`, `de`, `fr`,
/// `es`, `it`, `pt`, `nl` or `auto`) and the register (`prose`, `casual`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hints {
    /// The speech engine.
    pub asr: String,
    /// The language.
    pub lang: String,
    /// The register.
    pub style: String,
}

/// The daemon's tagger engine, as this crate sees it.
pub trait CleanupEngine: Send + Sync {
    /// The catalogue id of the model (`dettivo-cleanup-v1`).
    fn model(&self) -> String;
    /// The rows for `pieces` (each atom's core with its glued
    /// punctuation) within `timeout`, with the model's runtime config; an
    /// error names why, with no dictated text in it.
    fn tag(
        &self,
        pieces: &[String],
        hints: &Hints,
        timeout: Duration,
    ) -> Result<(Rows, Arc<RuntimeConfig>), String>;
}

/// Which heads apply: deletions follow `removeFillers`; punctuation,
/// case and written forms follow `smartPunctuation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heads {
    /// Delete fillers, openers, restarts and corrected words.
    pub delete: bool,
    /// Punctuate, case and write out numbers and addresses.
    pub punctuate: bool,
}

/// Every stage of one decode, for the parity tests and the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    /// The atoms of the text.
    pub atoms: Vec<Atom>,
    /// The action tag per atom.
    pub path: Vec<usize>,
    /// Which atoms survive.
    pub keep: Vec<bool>,
    /// The punctuation class per surviving atom.
    pub punct: Vec<usize>,
    /// The case class per atom.
    pub case: Vec<usize>,
    /// The written-form tag per atom.
    pub itn: Vec<usize>,
    /// The cleaned text.
    pub text: String,
}

/// Decodes `rows` for `text` under `heads`; `lang` picks the number words
/// read first (`de`, else English). `None` when the rows do not cover the
/// text's atoms or the text has no words.
pub fn decode(
    text: &str,
    rows: &Rows,
    cfg: &RuntimeConfig,
    heads: Heads,
    lang: &str,
) -> Option<Decoded> {
    let atoms = atomize(text);
    if atoms.is_empty() || (atoms.len() == 1 && atoms[0].core.is_empty()) {
        return None;
    }
    if rows.atoms() != atoms.len() {
        return None;
    }
    let n = atoms.len();
    let (path, keep) = if heads.delete {
        let emissions: Vec<[f64; 15]> = (0..n).map(|i| rows.action(i)).collect();
        let decoded = viterbi::decode(&emissions, cfg, KEEP_BIAS);
        let keep = kernel::keep_mask(&atoms, &decoded.path, &decoded.posteriors);
        (decoded.path, keep)
    } else {
        (vec![0; n], vec![true; n])
    };
    let survivors = keep.iter().filter(|k| **k).count();
    let (punct, case, itn) = if heads.punctuate {
        (
            heads::punct_tags(&atoms, &keep, rows, cfg),
            heads::case_tags(rows),
            heads::itn_tags(rows),
        )
    } else {
        (vec![0; survivors], vec![0; n], vec![0; n])
    };
    let text = reconstruct::reconstruct(&atoms, &keep, &punct, &case, &itn, lang);
    Some(Decoded {
        atoms,
        path,
        keep,
        punct,
        case,
        itn,
        text,
    })
}
