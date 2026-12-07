//! The action CRF's constrained decode: Viterbi for the best legal tag
//! path and forward-backward for each atom's posterior of that tag, both
//! in `f64` over the masked transitions, with a bias against leaving
//! `KEEP` so an uncertain atom stays as dictated.

use super::labels::{ACTION, RuntimeConfig, masks};

/// The score of an illegal start, transition or end.
const NEG_INF: f64 = -1e9;
const K: usize = ACTION.len();

/// The best tag per atom and the posterior of every tag per atom.
pub(crate) struct Decoded {
    pub path: Vec<usize>,
    pub posteriors: Vec<[f64; K]>,
}

/// Decodes `emissions` (one row of `K` scores per atom). The recurrences
/// read as the reference's, index for index.
#[allow(clippy::needless_range_loop)]
pub(crate) fn decode(emissions: &[[f64; K]], cfg: &RuntimeConfig, keep_bias: f64) -> Decoded {
    let a = emissions.len();
    if a == 0 {
        return Decoded {
            path: Vec::new(),
            posteriors: Vec::new(),
        };
    }
    let m = masks();
    let mut trans = [[NEG_INF; K]; K];
    let mut start = [NEG_INF; K];
    let mut end = [NEG_INF; K];
    for i in 0..K {
        for j in 0..K {
            if m.trans[i][j] {
                trans[i][j] = f64::from(cfg.crf_transitions[i][j]);
                if i == 0 && j != 0 {
                    trans[i][j] -= keep_bias;
                }
            }
        }
        if m.start[i] {
            start[i] = f64::from(cfg.crf_start[i]) - if i != 0 { keep_bias } else { 0.0 };
        }
        if m.end[i] {
            end[i] = f64::from(cfg.crf_end[i]);
        }
    }

    let mut dp = vec![[NEG_INF; K]; a];
    let mut back = vec![[0usize; K]; a];
    for j in 0..K {
        dp[0][j] = start[j] + emissions[0][j];
    }
    for t in 1..a {
        for j in 0..K {
            let (best, score) = argmax((0..K).map(|i| dp[t - 1][i] + trans[i][j]));
            dp[t][j] = score + emissions[t][j];
            back[t][j] = best;
        }
    }
    let (last, _) = argmax((0..K).map(|j| dp[a - 1][j] + end[j]));
    let mut path = vec![0; a];
    path[a - 1] = last;
    for t in (0..a - 1).rev() {
        path[t] = back[t + 1][path[t + 1]];
    }

    let mut alpha = vec![[NEG_INF; K]; a];
    for j in 0..K {
        alpha[0][j] = start[j] + emissions[0][j];
    }
    for t in 1..a {
        for j in 0..K {
            alpha[t][j] =
                logsumexp((0..K).map(|i| alpha[t - 1][i] + trans[i][j])) + emissions[t][j];
        }
    }
    let log_z = logsumexp((0..K).map(|j| alpha[a - 1][j] + end[j]));
    let mut beta = vec![[NEG_INF; K]; a];
    beta[a - 1] = end;
    for t in (0..a - 1).rev() {
        for i in 0..K {
            beta[t][i] =
                logsumexp((0..K).map(|j| trans[i][j] + emissions[t + 1][j] + beta[t + 1][j]));
        }
    }
    let posteriors = (0..a)
        .map(|t| {
            let mut row = [0.0; K];
            for j in 0..K {
                row[j] = (alpha[t][j] + beta[t][j] - log_z).clamp(-50.0, 0.0).exp();
            }
            row
        })
        .collect();
    Decoded { path, posteriors }
}

/// The index and value of the first maximum, as `numpy.argmax` picks it.
fn argmax(values: impl Iterator<Item = f64>) -> (usize, f64) {
    let mut best = (0, f64::NEG_INFINITY);
    for (i, v) in values.enumerate() {
        if v > best.1 {
            best = (i, v);
        }
    }
    best
}

fn logsumexp(values: impl Iterator<Item = f64> + Clone) -> f64 {
    let m = values.clone().fold(f64::NEG_INFINITY, f64::max);
    if m <= NEG_INF / 2.0 {
        return NEG_INF;
    }
    let terms: Vec<f64> = values.map(|v| (v - m).exp()).collect();
    m + pairwise_sum(&terms).ln()
}

/// `numpy.sum` over a short array: eight partial sums combined pairwise,
/// then the rest added in order, so the posteriors match the reference's
/// to the last bit.
fn pairwise_sum(v: &[f64]) -> f64 {
    if v.len() < 8 {
        return v.iter().fold(0.0, |acc, x| acc + x);
    }
    let mut r = [0.0; 8];
    r.copy_from_slice(&v[..8]);
    let whole = v.len() - v.len() % 8;
    for chunk in v[8..whole].chunks(8) {
        for (acc, x) in r.iter_mut().zip(chunk) {
            *acc += x;
        }
    }
    let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
    for x in &v[whole..] {
        res += x;
    }
    res
}

#[cfg(test)]
mod tests {
    use super::super::labels::{CASE, ITN, PUNCT, id};
    use super::*;

    fn flat() -> RuntimeConfig {
        RuntimeConfig {
            schema_version: 1,
            action_labels: ACTION.map(String::from).to_vec(),
            punct_labels: PUNCT.map(String::from).to_vec(),
            case_labels: CASE.map(String::from).to_vec(),
            itn_labels: ITN.map(String::from).to_vec(),
            crf_transitions: vec![vec![0.0; K]; K],
            crf_start: vec![0.0; K],
            crf_end: vec![0.0; K],
            punct_pair_weight: vec![vec![0.0; 132]; 9],
            punct_pair_bias: vec![0.0; 9],
        }
    }

    #[test]
    fn a_strong_filler_decodes_and_an_orphan_reparandum_never_does() {
        let mut filler = [[0.0; K]; 3];
        filler[1][id(&ACTION, "S_FILLER")] = 5.0;
        let out = decode(&filler, &flat(), 0.35);
        assert_eq!(out.path, vec![0, id(&ACTION, "S_FILLER"), 0]);
        assert!(out.posteriors[1][id(&ACTION, "S_FILLER")] > 0.9);
        let sum: f64 = out.posteriors[0].iter().sum();
        assert!((sum - 1.0).abs() < 1e-9, "{sum}");

        let mut orphan = [[0.0; K]; 2];
        orphan[1][id(&ACTION, "B_REPARANDUM")] = 50.0;
        let out = decode(&orphan, &flat(), 0.35);
        assert_ne!(
            out.path[1],
            id(&ACTION, "B_REPARANDUM"),
            "a reparandum cannot end the text"
        );
        assert!(decode(&[], &flat(), 0.35).path.is_empty());
    }
}
