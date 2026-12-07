//! Builds the cleaned text from the surviving atoms: each core in its
//! decided case, each separator with its decided mark, written-form spans
//! joined through the grammar, doubled spaces collapsed outside protected
//! tokens and trailing spaces dropped. A protected token comes back byte
//! for byte.

use super::atoms::Atom;
use super::itn::format_span;
use super::labels::{CASE, ITN, PUNCT};

fn first_alpha(core: &str, f: impl Fn(char) -> String) -> String {
    match core.char_indices().find(|(_, c)| c.is_alphabetic()) {
        Some((i, c)) => format!("{}{}{}", &core[..i], f(c), &core[i + c.len_utf8()..]),
        None => core.to_string(),
    }
}

fn apply_case(core: &str, tag: usize, protected: bool) -> String {
    if protected || core.is_empty() {
        return core.to_string();
    }
    match CASE[tag] {
        "CAP_FIRST" => first_alpha(core, |c| c.to_uppercase().collect()),
        "LOWER_FIRST" => first_alpha(core, |c| c.to_lowercase().collect()),
        "ALL_CAPS" => core.to_uppercase(),
        _ => core.to_string(),
    }
}

fn apply_punct(sep: &str, tag: usize, is_last: bool) -> String {
    let label = PUNCT[tag];
    if label == "KEEP_RAW" {
        return sep.to_string();
    }
    let mut ws = &sep[sep.trim_end().len()..];
    if !is_last && ws.is_empty() {
        ws = " ";
    }
    let after = |space_only: bool| -> String {
        if is_last {
            String::new()
        } else if space_only || !ws.contains('\n') {
            " ".into()
        } else {
            ws.into()
        }
    };
    match label {
        "STRIP_PUNCT" => after(false),
        "SET_COMMA" => format!(",{}", after(true)),
        "SET_PERIOD" => format!(".{}", after(false)),
        "SET_QUESTION" => format!("?{}", after(false)),
        "SET_EXCLAMATION" => format!("!{}", after(false)),
        "SET_COLON" => format!(":{}", after(true)),
        "SET_NEWLINE" => "\n".into(),
        "SET_BULLET" => "\n- ".into(),
        _ => sep.to_string(),
    }
}

/// The cleaned text. `punct` has one class per surviving atom, `case` and
/// `itn` one per atom; `lang` picks the number words read first.
pub(crate) fn reconstruct(
    atoms: &[Atom],
    keep: &[bool],
    punct: &[usize],
    case: &[usize],
    itn: &[usize],
    lang: &str,
) -> String {
    let surviving: Vec<usize> = (0..atoms.len()).filter(|&i| keep[i]).collect();
    if surviving.is_empty() {
        return atoms.iter().map(Atom::raw).collect();
    }
    let m = surviving.len();
    let mut cores = Vec::with_capacity(m);
    let mut seps = Vec::with_capacity(m);
    for (pos, &orig) in surviving.iter().enumerate() {
        let atom = &atoms[orig];
        cores.push(apply_case(&atom.core, case[orig], atom.protected));
        let is_last = pos == m - 1;
        let raw_sep = if is_last && orig < atoms.len() - 1 {
            atom.trailing_sep.trim_end()
        } else {
            atom.trailing_sep.as_str()
        };
        seps.push(apply_punct(raw_sep, punct[pos], is_last));
    }
    // (text, is a protected core) pieces: doubled spaces collapse
    // everywhere but inside a protected core, which never starts or ends
    // with a space, so no run crosses its edge.
    let mut parts: Vec<(String, bool)> = Vec::new();
    if !atoms[0].leading_ws.is_empty() {
        parts.push((atoms[0].leading_ws.clone(), false));
    }
    let label = |pos: usize| ITN[itn[surviving[pos]]];
    let protected = |pos: usize| atoms[surviving[pos]].protected;
    let mut i = 0;
    while i < m {
        if let Some(kind) = label(i).strip_prefix("B_").filter(|_| !protected(i)) {
            let inside = format!("I_{kind}");
            let mut j = i + 1;
            while j < m && label(j) == inside && !protected(j) {
                j += 1;
            }
            if let Some(formatted) = format_span(kind, &cores[i..j], lang) {
                parts.push((formatted + &seps[j - 1], false));
                i = j;
                continue;
            }
        }
        parts.push((cores[i].clone(), protected(i)));
        parts.push((seps[i].clone(), false));
        i += 1;
    }
    let mut text = String::new();
    for (piece, keep_as_is) in &parts {
        for c in piece.chars() {
            if !keep_as_is && c == ' ' && text.ends_with(' ') {
                continue;
            }
            text.push(c);
        }
    }
    if atoms[atoms.len() - 1].trailing_sep.ends_with('\n') {
        text
    } else {
        text.trim_end_matches(' ').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::super::atoms::atomize;
    use super::super::labels::id;
    use super::*;

    fn tag(labels: &[&str], name: &str) -> usize {
        labels.iter().position(|l| *l == name).unwrap()
    }

    #[test]
    fn marks_case_and_written_form_rebuild_the_text() {
        let atoms = atomize("so we need fifty milliseconds");
        let keep = [false, true, true, true, true];
        let p = |n| tag(&PUNCT, n);
        let punct = [p("KEEP_RAW"), p("KEEP_RAW"), p("KEEP_RAW"), p("SET_PERIOD")];
        let case = [0, id(&CASE, "CAP_FIRST"), 0, 0, 0];
        let itn = [0, 0, 0, tag(&ITN, "B_UNIT"), tag(&ITN, "I_UNIT")];
        assert_eq!(
            reconstruct(&atoms, &keep, &punct, &case, &itn, "en"),
            "We need 50 ms."
        );
    }

    #[test]
    fn a_protected_token_keeps_its_spaces_and_case() {
        let atoms = atomize("run `a  b`  now");
        let keep = [true; 3];
        let punct = [0, 0, 0];
        let case = [0, id(&CASE, "ALL_CAPS"), 0];
        assert_eq!(
            reconstruct(&atoms, &keep, &punct, &case, &[0; 3], "en"),
            "run `a  b` now"
        );
    }
}
