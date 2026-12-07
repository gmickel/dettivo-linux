//! Splits a batch of atoms into model windows. The tagger reads at most
//! 256 tokens: four conditioning tokens and the end token leave 251 for
//! the atoms, so a long batch runs as several windows, each ending after a
//! sentence end in its second half when it has one. Only an atom's first
//! token is read, so an atom longer than a window keeps its first 251.

use std::ops::Range;

/// The model's longest input.
pub const MAX_TOKENS: usize = 256;
/// Tokens per window left for atoms.
pub const BODY: usize = MAX_TOKENS - 5;

/// Atom ranges whose token counts (each capped at `body`) fit in `body`;
/// `ends_sentence` marks the atoms a window would rather end after.
pub fn split(lengths: &[usize], ends_sentence: &[bool], body: usize) -> Vec<Range<usize>> {
    let len = |i: usize| lengths[i].min(body);
    let mut out = Vec::new();
    let (mut start, mut count) = (0, 0);
    for i in 0..lengths.len() {
        while count + len(i) > body && i > start {
            let half = start + (i - start) / 2;
            let cut = (half..i)
                .rev()
                .find(|&k| ends_sentence[k])
                .map_or(i, |k| k + 1);
            out.push(start..cut);
            count = (cut..i).map(len).sum();
            start = cut;
        }
        count += len(i);
    }
    if start < lengths.len() {
        out.push(start..lengths.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_batch_is_one_window() {
        assert_eq!(split(&[3, 2, 4], &[false, true, false], BODY), vec![0..3]);
        assert!(split(&[], &[], BODY).is_empty());
    }

    #[test]
    fn a_long_batch_ends_its_windows_at_sentence_ends() {
        let lengths = vec![2; 10];
        let mut ends = vec![false; 10];
        ends[3] = true;
        assert_eq!(split(&lengths, &ends, 10), vec![0..4, 4..9, 9..10]);
        assert_eq!(split(&lengths, &[false; 10], 10), vec![0..5, 5..10]);
    }

    #[test]
    fn an_atom_longer_than_a_window_has_one_to_itself() {
        assert_eq!(
            split(&[2, 400, 2], &[false; 3], BODY),
            vec![0..1, 1..2, 2..3]
        );
    }
}
