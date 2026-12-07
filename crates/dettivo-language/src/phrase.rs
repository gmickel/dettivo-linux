//! The spoken phrases a dictation acts on: `[dictation] stop_phrase`, which
//! ends a hands-free take and is left out of its text, and
//! `[dictation] clipboard_phrase`, which the clipboard's text replaces as
//! the take is inserted. A phrase matches as whole words: the text splits
//! at whitespace and each word is compared in lower case without the
//! punctuation at its edges, so "Stop, dictation." says "stop dictation"
//! and "stop-dictation" does not. A word of punctuation alone is skipped.

/// One whitespace-separated word of a text.
struct Word {
    /// Where the word starts, its leading punctuation included.
    start: usize,
    /// The word without the punctuation at its edges, as a byte range.
    core: (usize, usize),
    /// That core in lower case.
    folded: String,
}

/// The words of `text` that hold a letter or a digit.
fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut offset = 0;
    while let Some(begin) = rest.find(|c: char| !c.is_whitespace()) {
        let len = rest[begin..]
            .find(char::is_whitespace)
            .unwrap_or(rest.len() - begin);
        let token = &rest[begin..begin + len];
        let core = token.trim_matches(|c: char| !c.is_alphanumeric());
        if !core.is_empty() {
            let lead = token.len()
                - token
                    .trim_start_matches(|c: char| !c.is_alphanumeric())
                    .len();
            let start = offset + begin;
            out.push(Word {
                start,
                core: (start + lead, start + lead + core.len()),
                folded: core.to_lowercase(),
            });
        }
        offset += begin + len;
        rest = &rest[begin + len..];
    }
    out
}

/// The phrase's words in lower case; empty when it names none.
fn phrase_words(phrase: &str) -> Vec<String> {
    words(phrase).into_iter().map(|w| w.folded).collect()
}

fn same(words: &[Word], phrase: &[String]) -> bool {
    words.len() == phrase.len() && words.iter().zip(phrase).all(|(w, p)| w.folded == *p)
}

/// The first word of `phrase` where it ends `text`, when it does.
fn trailing<'a>(text_words: &'a [Word], phrase: &[String]) -> Option<&'a Word> {
    let from = text_words.len().checked_sub(phrase.len())?;
    (!phrase.is_empty() && same(&text_words[from..], phrase)).then(|| &text_words[from])
}

/// True when the last words of `text` are `phrase`.
pub fn ends_with(text: &str, phrase: &str) -> bool {
    trailing(&words(text), &phrase_words(phrase)).is_some()
}

/// `text` without `phrase` at its end, and without the whitespace and the
/// joining punctuation (`,` `;` `:` and dashes) left before it; `None` when
/// the text does not end with the phrase. The text may come back empty.
pub fn strip_trailing(text: &str, phrase: &str) -> Option<String> {
    let text_words = words(text);
    let first = trailing(&text_words, &phrase_words(phrase))?;
    let head = text[..first.start].trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-' | '\u{2013}' | '\u{2014}')
    });
    Some(head.to_string())
}

/// `text` with each whole-word use of `phrase` replaced by `with`, verbatim;
/// the punctuation around a use stays. `None` when the phrase is not used.
pub fn replace(text: &str, phrase: &str, with: &str) -> Option<String> {
    let phrase = phrase_words(phrase);
    if phrase.is_empty() {
        return None;
    }
    let text_words = words(text);
    let mut out = String::with_capacity(text.len() + with.len());
    let (mut copied, mut i, mut found) = (0, 0, false);
    while i + phrase.len() <= text_words.len() {
        let run = &text_words[i..i + phrase.len()];
        if same(run, &phrase) {
            out.push_str(&text[copied..run[0].core.0]);
            out.push_str(with);
            copied = run[run.len() - 1].core.1;
            i += phrase.len();
            found = true;
        } else {
            i += 1;
        }
    }
    found.then(|| {
        out.push_str(&text[copied..]);
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailing_phrase_matches_in_any_case_and_punctuation() {
        assert!(ends_with("Send it. Stop dictation.", "stop dictation"));
        assert!(ends_with("send it, STOP, dictation!", "Stop Dictation"));
        assert!(ends_with("send it stop — dictation", "stop dictation"));
        assert!(ends_with("stop dictation", "stop dictation"));
    }

    #[test]
    fn a_hyphenated_or_inner_phrase_does_not_end_the_take() {
        assert!(!ends_with("send it stop-dictation", "stop dictation"));
        assert!(!ends_with("stop dictation and send it", "stop dictation"));
        assert!(!ends_with("dictation", "stop dictation"));
        assert!(!ends_with("nonstop dictation", "stop dictation"));
    }

    #[test]
    fn an_empty_phrase_matches_nothing() {
        assert!(!ends_with("anything", ""));
        assert!(!ends_with("anything", " ,. "));
        assert_eq!(strip_trailing("anything", ""), None);
        assert_eq!(replace("anything", "", "x"), None);
        assert!(!ends_with("", "stop dictation"));
    }

    #[test]
    fn stripping_drops_the_phrase_and_the_joining_punctuation_before_it() {
        let strip = |t| strip_trailing(t, "stop dictation");
        assert_eq!(
            strip("Send the report, stop dictation.").as_deref(),
            Some("Send the report")
        );
        assert_eq!(
            strip("Send the report. Stop dictation.").as_deref(),
            Some("Send the report.")
        );
        assert_eq!(
            strip("Send it -- stop dictation").as_deref(),
            Some("Send it")
        );
        assert_eq!(
            strip("Ship it \u{2014} \"stop dictation\"").as_deref(),
            Some("Ship it")
        );
        assert_eq!(
            strip("Was it fine? stop dictation").as_deref(),
            Some("Was it fine?")
        );
        assert_eq!(strip("send it stop-dictation"), None);
    }

    #[test]
    fn a_take_of_the_phrase_alone_strips_to_nothing() {
        assert_eq!(
            strip_trailing("Stop dictation.", "stop dictation").as_deref(),
            Some("")
        );
        assert_eq!(
            strip_trailing("  , stop dictation", "stop dictation").as_deref(),
            Some("")
        );
    }

    #[test]
    fn every_use_of_the_clipboard_phrase_takes_the_clipboard_verbatim() {
        let clip = "src/main.rs:42";
        assert_eq!(
            replace("Open my clipboard and fix it.", "my clipboard", clip).as_deref(),
            Some("Open src/main.rs:42 and fix it.")
        );
        assert_eq!(
            replace("My clipboard, then MY CLIPBOARD.", "my clipboard", "x").as_deref(),
            Some("x, then x.")
        );
        assert_eq!(
            replace("(my clipboard)", "my clipboard", "\"q\" & $1").as_deref(),
            Some("(\"q\" & $1)")
        );
        assert_eq!(replace("my clipboards", "my clipboard", "x"), None);
        assert_eq!(replace("my-clipboard", "my clipboard", "x"), None);
        assert_eq!(
            replace("Grüße my clipboard", "MY clipboard", "ü").as_deref(),
            Some("Grüße ü")
        );
    }
}
