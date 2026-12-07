//! Lossless atomization: the text split into whitespace-delimited atoms,
//! each `leading_ws + core + trailing_sep`, so the atoms joined give the
//! text back byte for byte. Trailing punctuation sits in the separator,
//! where the punctuation head can change it, and a protected token (a
//! path, address, backticked span, flag, version or code identifier) is
//! one opaque atom the decoder never deletes or recases.

use crate::raw::protect::{self, has_joined_separator, is_email, is_url, trailing_punctuation};

/// One atom of the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Atom {
    /// Whitespace before the first atom; empty on every other.
    pub leading_ws: String,
    /// The word, or the protected token.
    pub core: String,
    /// Punctuation and whitespace up to the next atom.
    pub trailing_sep: String,
    /// Never deleted, recased or reformatted.
    pub protected: bool,
}

impl Atom {
    /// The atom as it stands in the text.
    pub fn raw(&self) -> String {
        format!("{}{}{}", self.leading_ws, self.core, self.trailing_sep)
    }

    /// The punctuation glued to the core, which the encoder sees.
    pub fn trailing_punct(&self) -> &str {
        let end = self
            .trailing_sep
            .find(char::is_whitespace)
            .unwrap_or(self.trailing_sep.len());
        &self.trailing_sep[..end]
    }

    /// The separator holds a comma, dash or semicolon.
    pub fn has_comma_or_dash(&self) -> bool {
        self.trailing_sep
            .contains([',', '-', '\u{2013}', '\u{2014}', ';'])
    }

    /// The separator ends a sentence or a line.
    pub fn has_terminal_punct(&self) -> bool {
        self.trailing_sep.contains(['.', '!', '?', '\n'])
    }
}

const CLOSERS: &[char] = &[
    '.', ',', ';', ':', '!', '?', '"', '\'', '\u{201d}', '\u{2019}', ')', ']', '}',
];

/// Splits `text` into atoms. An empty text has none; a text of only
/// whitespace is one atom with an empty core.
pub fn atomize(text: &str) -> Vec<Atom> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n == 0 {
        return Vec::new();
    }
    let s = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let spans = protect::scan(&chars);
    let mut next_span = 0;
    let mut atoms: Vec<Atom> = Vec::new();
    let mut i = 0;
    while i < n && chars[i].is_whitespace() {
        i += 1;
    }
    let mut leading_ws = s(0, i);
    if i == n {
        return vec![Atom {
            leading_ws,
            core: String::new(),
            trailing_sep: String::new(),
            protected: false,
        }];
    }
    while i < n {
        while next_span < spans.len() && spans[next_span].end <= i {
            next_span += 1;
        }
        if next_span < spans.len() && spans[next_span].start == i {
            // A protected span with whatever is glued to it. Text after a
            // closing mark stays in the core, marks included, so nothing
            // between the span and the next whitespace is lost.
            let start = spans[next_span].start;
            let mut core_end = spans[next_span].end;
            let mut j = core_end;
            while j < n && !chars[j].is_whitespace() {
                if spans.get(next_span + 1).is_some_and(|p| p.start == j) {
                    break;
                }
                j += 1;
                if !CLOSERS.contains(&chars[j - 1]) {
                    core_end = j;
                }
            }
            let sep_start = core_end;
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            atoms.push(Atom {
                leading_ws: std::mem::take(&mut leading_ws),
                core: s(start, core_end),
                trailing_sep: s(sep_start, j),
                protected: true,
            });
            i = j;
            continue;
        }
        let mut run_end = i;
        while run_end < n && !chars[run_end].is_whitespace() {
            run_end += 1;
        }
        let in_span = spans
            .get(next_span)
            .is_some_and(|p| i <= p.start && p.end <= run_end);
        let trail = trailing_punctuation(&chars[i..run_end]);
        let core_end = if trail == run_end - i {
            run_end
        } else {
            run_end - trail
        };
        let mut ws_end = run_end;
        while ws_end < n && chars[ws_end].is_whitespace() {
            ws_end += 1;
        }
        let core = s(i, core_end);
        atoms.push(Atom {
            leading_ws: std::mem::take(&mut leading_ws),
            protected: in_span || is_protected_core(&core),
            core,
            trailing_sep: s(core_end, ws_end),
        });
        i = ws_end;
    }
    atoms
}

const WRAPPERS: &[char] = &[
    '(', '[', '{', '"', '\'', '\u{201c}', '\u{2018}', ')', ']', '}', '\u{2019}',
];

/// A core that is code rather than prose: a backticked span, an address,
/// a path or dotted name, a CLI flag, a version, or a camelCase,
/// PascalCase or snake_case identifier.
pub fn is_protected_core(core: &str) -> bool {
    if core.is_empty() {
        return false;
    }
    if core.chars().count() >= 3 && core.starts_with('`') && core.ends_with('`') {
        return true;
    }
    let stripped = core.trim_matches(WRAPPERS);
    if stripped.is_empty() {
        return false;
    }
    let chars: Vec<char> = stripped.chars().collect();
    if is_url(&chars) || is_email(&chars) || has_joined_separator(&chars) {
        return true;
    }
    let matches = |re: &fancy_regex::Regex| re.is_match(stripped).unwrap_or(false);
    matches(crate::polish::text::re!(
        r"^--?[A-Za-z][A-Za-z0-9_-]*(?:=.*)?$"
    )) || matches(crate::polish::text::re!(
        r"^v?\d+\.\d+(?:\.\d+)*(?:[-+][A-Za-z0-9.-]+)?$"
    )) || matches(crate::polish::text::re!(
        r"^(?:[a-z]+[A-Z][A-Za-z0-9]*|[A-Z][a-z]+[A-Z][A-Za-z0-9]*|[A-Za-z0-9]+_[A-Za-z0-9_]+)$"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(atoms: &[Atom]) -> String {
        atoms.iter().map(Atom::raw).collect()
    }

    #[test]
    fn atoms_give_the_text_back_with_punctuation_in_the_separator() {
        let text = "  Um, open src/app/index.ts. Then (see `a  b`), ok?\n";
        let atoms = atomize(text);
        assert_eq!(joined(&atoms), text);
        assert_eq!(atoms[0].leading_ws, "  ");
        assert_eq!(
            (atoms[0].core.as_str(), atoms[0].trailing_sep.as_str()),
            ("Um", ", ")
        );
        assert!(atoms[2].protected && atoms[2].core == "src/app/index.ts");
        assert_eq!(atoms[2].trailing_sep, ". ");
        assert!(atoms.iter().any(|a| a.core == "`a  b`" && a.protected));
        assert!(atomize("").is_empty());
        assert_eq!(atomize("   ")[0].leading_ws, "   ");
    }

    /// The reference atomizer dropped a closing mark between a backticked
    /// span and text glued to it; here it stays in the core.
    #[test]
    fn text_glued_to_a_protected_span_is_never_dropped() {
        for text in [
            "`cargo build --release`don't\tgo",
            "`` `cargo build --release`n'est ",
            "été `cargo build --release`1,000 ~/work",
        ] {
            assert_eq!(joined(&atomize(text)), text, "{text}");
        }
        let atoms = atomize("run `x`'d, now");
        assert_eq!(atoms[1].core, "`x`'d");
        assert_eq!(atoms[1].trailing_sep, ", ");
    }

    #[test]
    fn code_shaped_cores_are_protected_and_prose_is_not() {
        for core in [
            "--dry-run",
            "-x",
            "v1.2.3",
            "2.5",
            "camelCase",
            "PascalCase",
            "snake_case",
            "`a`",
            "foo.bar()",
            "\"index.ts\"",
        ] {
            assert!(is_protected_core(core), "{core}");
        }
        for core in ["hello", "Straße", "-", "``", "Hello", "don't", "\"quoted\""] {
            assert!(!is_protected_core(core), "{core}");
        }
    }
}
