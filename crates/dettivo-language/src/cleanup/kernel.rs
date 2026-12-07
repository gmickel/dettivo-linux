//! The safety kernel between the CRF and the text: groups the decoded
//! tags into deletion spans and keeps a span whole whenever deleting it
//! could change what was meant. A protected token or a negation is never
//! deleted; `no`, `nein` and their kin go only as the cue of a confident
//! self-correction with its repair after it; an uncertain span stays; and
//! a decode that would delete everything deletes nothing.

use super::atoms::Atom;
use super::labels::{ACTION, id};

const KEEP: usize = id(&ACTION, "KEEP");
const B_OPENER: usize = id(&ACTION, "B_OPENER");
const I_OPENER: usize = id(&ACTION, "I_OPENER");
const S_FILLER: usize = id(&ACTION, "S_FILLER");
const B_FILLER: usize = id(&ACTION, "B_FILLER");
const I_FILLER: usize = id(&ACTION, "I_FILLER");
const E_FILLER: usize = id(&ACTION, "E_FILLER");
const S_RESTART: usize = id(&ACTION, "S_RESTART");
const B_RESTART: usize = id(&ACTION, "B_RESTART");
const I_RESTART: usize = id(&ACTION, "I_RESTART");
const E_RESTART: usize = id(&ACTION, "E_RESTART");
const B_REPARANDUM: usize = id(&ACTION, "B_REPARANDUM");
const I_REPARANDUM: usize = id(&ACTION, "I_REPARANDUM");
const B_CUE: usize = id(&ACTION, "B_CUE");
const I_CUE: usize = id(&ACTION, "I_CUE");

/// The lowest geometric-mean posterior a deletion span needs.
pub(crate) const MIN_SPAN_PROB: f64 = 0.50;
/// The lowest one a cue holding `no`, `nein` or a kin needs.
pub(crate) const MIN_CUE_NEGATION_PROB: f64 = 0.72;

/// Negations deleted in no role at all, in the seven languages.
const STRICT_NEGATIONS: &[&str] = &[
    "not",
    "never",
    "none",
    "nothing",
    "nobody",
    "cannot",
    "neither",
    "nor",
    "without",
    "nowhere",
    "hardly",
    "barely",
    "don't",
    "doesn't",
    "didn't",
    "won't",
    "wouldn't",
    "can't",
    "couldn't",
    "shouldn't",
    "isn't",
    "aren't",
    "wasn't",
    "weren't",
    "haven't",
    "hasn't",
    "hadn't",
    "mustn't",
    "ain't",
    "nicht",
    "nichts",
    "nie",
    "niemals",
    "niemand",
    "niemanden",
    "niemandem",
    "kein",
    "keine",
    "keinen",
    "keinem",
    "keiner",
    "keines",
    "keinerlei",
    "ohne",
    "weder",
    "noch",
    "nirgends",
    "nirgendwo",
    "kaum",
    "n'",
    "pas",
    "jamais",
    "rien",
    "personne",
    "aucun",
    "aucune",
    "sans",
    "ni",
    "nunca",
    "jamás",
    "nada",
    "nadie",
    "ningún",
    "ninguno",
    "ninguna",
    "sin",
    "tampoco",
    "mai",
    "niente",
    "nulla",
    "nessuno",
    "nessuna",
    "senza",
    "nemmeno",
    "neanche",
    "jamais",
    "ninguém",
    "nenhum",
    "nenhuma",
    "sem",
    "nem",
    "niet",
    "niets",
    "niks",
    "nooit",
    "geen",
    "zonder",
];

/// Negations in ordinary speech that a self-correction's cue may hold
/// ("Tuesday, actually no, Wednesday").
const CUE_ONLY_NEGATIONS: &[&str] = &["no", "nope", "nein", "ne", "nee", "non", "não"];

const QUOTES_AND_BRACKETS: &[char] = &[
    '\'', '"', '\u{201c}', '\u{201d}', '\u{2018}', '\u{2019}', '(', ')', '[', ']', '{', '}',
];

fn folded(core: &str) -> String {
    core.to_lowercase()
        .trim_matches(QUOTES_AND_BRACKETS)
        .to_string()
}

/// A negation deleted in no role (`not`, `nicht`, `pas`, any `n't`).
pub fn is_strict_negation(core: &str) -> bool {
    let low = folded(core);
    STRICT_NEGATIONS.contains(&low.as_str()) || low.ends_with("n't") || low.ends_with("n\u{2019}t")
}

/// A negation only a confident cue may delete (`no`, `nein`, `nee`).
pub fn is_cue_only_negation(core: &str) -> bool {
    CUE_ONLY_NEGATIONS.contains(&folded(core).as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Opener,
    Filler,
    Restart,
    RepairPair,
}

/// The deletion spans of a tag path, `(kind, start, end)`; a reparandum
/// and its cue are one span, accepted or kept whole, and a reparandum with
/// no cue after it is kept.
fn spans(tags: &[usize]) -> Vec<(Kind, usize, usize)> {
    let n = tags.len();
    let mut out = Vec::new();
    let mut i = 0;
    let run = |from: usize, inner: &[usize], closer: Option<usize>| {
        let mut j = from;
        while j < n && inner.contains(&tags[j]) {
            j += 1;
            if Some(tags[j - 1]) == closer {
                break;
            }
        }
        j
    };
    while i < n {
        match tags[i] {
            KEEP => i += 1,
            B_OPENER => {
                let j = run(i + 1, &[I_OPENER], None);
                out.push((Kind::Opener, i, j));
                i = j;
            }
            S_FILLER | S_RESTART => {
                let kind = if tags[i] == S_FILLER {
                    Kind::Filler
                } else {
                    Kind::Restart
                };
                out.push((kind, i, i + 1));
                i += 1;
            }
            B_FILLER => {
                let j = run(i + 1, &[I_FILLER, E_FILLER], Some(E_FILLER));
                out.push((Kind::Filler, i, j));
                i = j;
            }
            B_RESTART => {
                let j = run(i + 1, &[I_RESTART, E_RESTART], Some(E_RESTART));
                out.push((Kind::Restart, i, j));
                i = j;
            }
            B_REPARANDUM => {
                let mut j = run(i + 1, &[I_REPARANDUM], None);
                if j < n && tags[j] == B_CUE {
                    j = run(j + 1, &[I_CUE], None);
                    out.push((Kind::RepairPair, i, j));
                }
                i = j;
            }
            _ => i += 1,
        }
    }
    out
}

/// Which atoms survive: `false` marks a deleted atom.
pub(crate) fn keep_mask(atoms: &[Atom], tags: &[usize], posteriors: &[[f64; 15]]) -> Vec<bool> {
    let n = atoms.len();
    let mut keep = vec![true; n];
    for (kind, start, end) in spans(tags) {
        let logs: f64 = (start..end)
            .map(|k| posteriors[k][tags[k]].max(1e-6).ln())
            .sum();
        let span_prob = (logs / (end - start) as f64).exp();
        if span_prob < MIN_SPAN_PROB {
            continue;
        }
        let len = end - start;
        let exact_repeat = kind == Kind::Restart
            && end + len <= n
            && (0..len).all(|k| {
                atoms[start + k].core.to_lowercase() == atoms[end + k].core.to_lowercase()
            });
        // A stutter ("the the") may go whatever the cue rules say, but a
        // protected token or a negation never goes, repeated or not: the
        // reference let a repeat through, and "Do not not ship" lost a
        // `not` and "cacheKey cachekey" a token.
        let blocked = (start..end).any(|k| {
            let atom = &atoms[k];
            if atom.protected || is_strict_negation(&atom.core) {
                return true;
            }
            if !exact_repeat && is_cue_only_negation(&atom.core) {
                let in_cue = kind == Kind::RepairPair && matches!(tags[k], B_CUE | I_CUE);
                let repaired = end < n;
                return !(in_cue && repaired && span_prob >= MIN_CUE_NEGATION_PROB);
            }
            false
        });
        if !blocked {
            keep[start..end].fill(false);
        }
    }
    if n > 0 && !keep.contains(&true) {
        return vec![true; n];
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::super::atoms::atomize;
    use super::*;

    fn sure(tags: &[usize]) -> Vec<[f64; 15]> {
        tags.iter()
            .map(|&t| {
                let mut row = [0.0; 15];
                row[t] = 1.0;
                row
            })
            .collect()
    }

    #[test]
    fn negations_and_protected_tokens_survive_a_confident_deletion() {
        let atoms = atomize("please not index.ts now");
        let tags = [KEEP, S_FILLER, S_FILLER, KEEP];
        assert_eq!(keep_mask(&atoms, &tags, &sure(&tags)), vec![true; 4]);
        let atoms = atomize("so we go");
        let tags = [S_FILLER, KEEP, KEEP];
        assert_eq!(
            keep_mask(&atoms, &tags, &sure(&tags)),
            vec![false, true, true]
        );
    }

    #[test]
    fn a_cue_negation_goes_only_with_a_repair_after_it() {
        let atoms = atomize("Tuesday, actually no, Wednesday.");
        let tags = [B_REPARANDUM, B_CUE, I_CUE, KEEP];
        assert_eq!(
            keep_mask(&atoms, &tags, &sure(&tags)),
            vec![false, false, false, true]
        );
        let atoms = atomize("no, later");
        let tags = [S_FILLER, KEEP];
        assert_eq!(keep_mask(&atoms, &tags, &sure(&tags)), vec![true, true]);
    }

    #[test]
    fn uncertainty_an_orphan_and_deleting_everything_keep_the_text() {
        let atoms = atomize("um so");
        let tags = [S_FILLER, S_FILLER];
        let mut post = sure(&tags);
        post[0][S_FILLER] = 0.3;
        assert_eq!(keep_mask(&atoms, &tags, &post), vec![true, false]);
        assert_eq!(keep_mask(&atoms, &tags, &sure(&tags)), vec![true, true]);
        let atoms = atomize("Tuesday Wednesday");
        let tags = [B_REPARANDUM, KEEP];
        assert_eq!(keep_mask(&atoms, &tags, &sure(&tags)), vec![true, true]);
        assert!(is_strict_negation("Doesn\u{2019}t") && is_strict_negation("(nicht)"));
        // A repeated negation or protected token is never a stutter to drop.
        for text in ["Do not not ship", "Use cacheKey cachekey now"] {
            let atoms = atomize(text);
            let tags = [KEEP, S_RESTART, KEEP, KEEP];
            assert_eq!(
                keep_mask(&atoms, &tags, &sure(&tags)),
                vec![true; 4],
                "{text}"
            );
        }
        let atoms = atomize("we we ship");
        let tags = [S_RESTART, KEEP, KEEP];
        assert_eq!(
            keep_mask(&atoms, &tags, &sure(&tags)),
            vec![false, true, true]
        );
        assert!(is_cue_only_negation("Nein") && !is_cue_only_negation("Nine"));
    }
}
