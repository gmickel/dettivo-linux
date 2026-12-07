//! The first words a completion carries, so the OSD shows one line of
//! the take without a second request.

/// The longest `first_words` string, in characters.
pub const FIRST_WORDS_MAX_CHARS: usize = 72;

/// The first sentence of `text`, cut at the first sentence end and then at
/// [`FIRST_WORDS_MAX_CHARS`] with an ellipsis, so the OSD never shows more
/// than one line. Whitespace is collapsed.
pub fn first_words(text: &str) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = collapsed.len();
    let mut truncated = false;
    for (i, ch) in collapsed.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let rest = &collapsed[i + ch.len_utf8()..];
            if rest.is_empty() || rest.starts_with(' ') {
                end = i + ch.len_utf8();
                truncated = !rest.is_empty();
                break;
            }
        }
    }
    let mut out: String = collapsed[..end].to_string();
    if out.chars().count() > FIRST_WORDS_MAX_CHARS {
        out = out.chars().take(FIRST_WORDS_MAX_CHARS - 1).collect();
        out = out.trim_end().to_string();
        truncated = true;
    }
    if truncated && !out.ends_with('\u{2026}') {
        out.push('\u{2026}');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_words_is_one_sentence_on_one_line() {
        assert_eq!(
            first_words("Add a regression test. Then ship it."),
            "Add a regression test.\u{2026}"
        );
        assert_eq!(
            first_words("  ask   not what\n your country  "),
            "ask not what your country"
        );
        assert_eq!(first_words("Version 2.0 is out"), "Version 2.0 is out");
        let cut = first_words(&"word ".repeat(40));
        assert!(cut.ends_with('\u{2026}') && cut.chars().count() <= FIRST_WORDS_MAX_CHARS);
        assert_eq!(first_words(""), "");
    }
}
