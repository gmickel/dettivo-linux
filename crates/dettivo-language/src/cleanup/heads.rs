//! The punctuation, case and written-form decisions. Punctuation is
//! decided per surviving pair of neighbours from the two atoms'
//! projections and four seam features (was anything deleted between
//! them, did the left atom carry a comma or a sentence end, did the
//! deleted text carry one), so a deletion can move a sentence end. Every
//! change needs a confident class, and an uncertain one keeps the text as
//! dictated.

use super::Rows;
use super::atoms::Atom;
use super::labels::{CASE, ITN, PROJ, PUNCT, RuntimeConfig, id};

/// The least confidence a mark at a deletion seam needs.
const MIN_PUNCT_SEAM: f64 = 0.80;
/// The least a mark elsewhere needs.
const MIN_PUNCT_NONSEAM: f64 = 0.88;
/// The least a sentence end added to the last atom needs.
const MIN_PUNCT_EOS: f64 = 0.70;
/// The least a case change needs.
const MIN_CASE: f64 = 0.85;
/// The least a written-form tag needs.
const MIN_ITN: f64 = 0.85;

/// The confident class of `logits`, else `fallback`.
fn gated(logits: impl Iterator<Item = f64>, min: f64, fallback: usize) -> usize {
    let logits: Vec<f64> = logits.collect();
    let m = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = logits.iter().map(|x| (x - m).exp()).collect();
    let total: f64 = exps.iter().sum();
    let mut best = 0;
    for (i, e) in exps.iter().enumerate() {
        if *e > exps[best] {
            best = i;
        }
    }
    if best != fallback && exps[best] / total < min {
        fallback
    } else {
        best
    }
}

/// One punctuation class per surviving atom, for the mark after it.
pub(crate) fn punct_tags(
    atoms: &[Atom],
    keep: &[bool],
    rows: &Rows,
    cfg: &RuntimeConfig,
) -> Vec<usize> {
    let surviving: Vec<usize> = (0..atoms.len()).filter(|&i| keep[i]).collect();
    let m = surviving.len();
    let zeros = [0.0f32; PROJ];
    let terminal = |from: usize, to: usize| (from..to).any(|k| atoms[k].has_terminal_punct());
    let flag = |b: bool| if b { 1.0 } else { 0.0 };
    surviving
        .iter()
        .enumerate()
        .map(|(pos, &left)| {
            let (right_proj, deleted_between, deleted_term) = match surviving.get(pos + 1) {
                Some(&right) => (
                    rows.right(right),
                    right > left + 1,
                    terminal(left + 1, right),
                ),
                None => (
                    &zeros[..],
                    left < atoms.len() - 1,
                    terminal(left + 1, atoms.len()),
                ),
            };
            let raw_term = atoms[left].has_terminal_punct();
            let seam = [
                flag(deleted_between),
                flag(atoms[left].has_comma_or_dash()),
                flag(deleted_term),
                flag(raw_term),
            ];
            let features: Vec<f64> = rows
                .left(left)
                .iter()
                .chain(right_proj)
                .map(|&x| f64::from(x))
                .chain(seam)
                .collect();
            let logits = cfg
                .punct_pair_weight
                .iter()
                .zip(&cfg.punct_pair_bias)
                .map(|(w, b)| {
                    w.iter()
                        .zip(&features)
                        .map(|(w, x)| f64::from(*w) * x)
                        .sum::<f64>()
                        + f64::from(*b)
                });
            let min = if deleted_between {
                MIN_PUNCT_SEAM
            } else if pos + 1 == m && !raw_term {
                MIN_PUNCT_EOS
            } else {
                MIN_PUNCT_NONSEAM
            };
            gated(logits, min, id(&PUNCT, "KEEP_RAW"))
        })
        .collect()
}

/// One case class per atom.
pub(crate) fn case_tags(rows: &Rows) -> Vec<usize> {
    (0..rows.atoms())
        .map(|i| {
            let logits = rows.case(i).iter().map(|&x| f64::from(x));
            gated(logits, MIN_CASE, id(&CASE, "KEEP_RAW"))
        })
        .collect()
}

/// One written-form tag per atom.
pub(crate) fn itn_tags(rows: &Rows) -> Vec<usize> {
    (0..rows.atoms())
        .map(|i| {
            let logits = rows.itn(i).iter().map(|&x| f64::from(x));
            gated(logits, MIN_ITN, id(&ITN, "O"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsure_class_falls_back_and_a_sure_one_wins() {
        assert_eq!(gated([0.0, 1.0, 0.0].into_iter(), 0.85, 0), 0);
        assert_eq!(gated([0.0, 9.0, 0.0].into_iter(), 0.85, 0), 1);
        assert_eq!(
            gated([5.0, 5.0].into_iter(), 0.4, 1),
            0,
            "a tie keeps the first"
        );
    }
}
