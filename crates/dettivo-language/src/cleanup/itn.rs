//! The closed written-form grammar the tagger's spans pass through: a
//! span it marks as a number, a unit, an address or a URL is rewritten
//! only when these rules parse it whole (English and German cardinals,
//! `vierzehn Uhr dreißig`, `three o'clock`, `fifty milliseconds`,
//! `name at example dot com`); anything else stays as dictated.

const EN_UNITS: &[(&str, u128)] = &[
    ("zero", 0),
    ("oh", 0),
    ("one", 1),
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("six", 6),
    ("seven", 7),
    ("eight", 8),
    ("nine", 9),
    ("ten", 10),
    ("eleven", 11),
    ("twelve", 12),
    ("thirteen", 13),
    ("fourteen", 14),
    ("fifteen", 15),
    ("sixteen", 16),
    ("seventeen", 17),
    ("eighteen", 18),
    ("nineteen", 19),
];
const EN_TENS: &[(&str, u128)] = &[
    ("twenty", 20),
    ("thirty", 30),
    ("forty", 40),
    ("fifty", 50),
    ("sixty", 60),
    ("seventy", 70),
    ("eighty", 80),
    ("ninety", 90),
];
const DE_UNITS: &[(&str, u128)] = &[
    ("null", 0),
    ("eins", 1),
    ("ein", 1),
    ("eine", 1),
    ("zwei", 2),
    ("zwo", 2),
    ("drei", 3),
    ("vier", 4),
    ("fünf", 5),
    ("sechs", 6),
    ("sieben", 7),
    ("acht", 8),
    ("neun", 9),
    ("zehn", 10),
    ("elf", 11),
    ("zwölf", 12),
    ("dreizehn", 13),
    ("vierzehn", 14),
    ("fünfzehn", 15),
    ("sechzehn", 16),
    ("siebzehn", 17),
    ("achtzehn", 18),
    ("neunzehn", 19),
];
const DE_TENS: &[(&str, u128)] = &[
    ("zwanzig", 20),
    ("dreißig", 30),
    ("dreissig", 30),
    ("vierzig", 40),
    ("fünfzig", 50),
    ("sechzig", 60),
    ("siebzig", 70),
    ("achtzig", 80),
    ("neunzig", 90),
];
const UNIT_ABBREV: &[(&str, &str)] = &[
    ("millisecond", "ms"),
    ("milliseconds", "ms"),
    ("millisekunde", "ms"),
    ("millisekunden", "ms"),
    ("second", "s"),
    ("seconds", "s"),
    ("sekunde", "s"),
    ("sekunden", "s"),
    ("kilobyte", "KB"),
    ("kilobytes", "KB"),
    ("megabyte", "MB"),
    ("megabytes", "MB"),
    ("gigabyte", "GB"),
    ("gigabytes", "GB"),
    ("terabyte", "TB"),
    ("terabytes", "TB"),
    ("percent", "%"),
    ("prozent", "%"),
    ("kilometer", "km"),
    ("kilometers", "km"),
    ("kilometern", "km"),
    ("meter", "m"),
    ("meters", "m"),
    ("metern", "m"),
    ("centimeter", "cm"),
    ("centimeters", "cm"),
    ("zentimeter", "cm"),
    ("millimeter", "mm"),
    ("millimeters", "mm"),
    ("kilogram", "kg"),
    ("kilograms", "kg"),
    ("kilogramm", "kg"),
    ("gram", "g"),
    ("grams", "g"),
    ("gramm", "g"),
    ("euro", "\u{20ac}"),
    ("euros", "\u{20ac}"),
    ("dollar", "$"),
    ("dollars", "$"),
];

fn look(table: &[(&str, u128)], word: &str) -> Option<u128> {
    table.iter().find(|(w, _)| *w == word).map(|(_, v)| *v)
}

fn digits(word: &str) -> Option<u128> {
    (!word.is_empty() && word.chars().all(|c| c.is_ascii_digit()))
        .then(|| word.parse().ok())
        .flatten()
}

/// One group of an English cardinal: `hundreds` is the multiplier said
/// before `hundred`, `tens` and `ones` what follows it.
#[derive(Default)]
struct Group {
    hundreds: Option<u128>,
    tens: Option<u128>,
    ones: Option<u128>,
    /// A digit word filled the group's small part.
    closed: bool,
}

impl Group {
    fn small(&self) -> Option<u128> {
        (self.tens.is_some() || self.ones.is_some())
            .then(|| self.tens.unwrap_or(0) + self.ones.unwrap_or(0))
    }

    fn value(&self) -> Option<u128> {
        match (self.hundreds, self.small()) {
            (None, None) => None,
            (h, s) => Some(h.unwrap_or(0) * 100 + s.unwrap_or(0)),
        }
    }
}

/// A spoken English cardinal, read by position: a ten opens its group, a
/// one or teen follows only an empty group or a ten (then 1 to 9),
/// `hundred` comes once per group, `thousand` once, and `and` only after
/// either. A hyphen joins a ten and a 1 to 9 ("twenty-one"). A sequence
/// ("one two three"), a range ("five-six") or a year read in pairs
/// ("nineteen eighty-four") is no number, so the span stays as dictated,
/// and so does a leading `-`, a sign this grammar does not write.
fn en_number(words: &[String]) -> Option<u128> {
    let mut parts = Vec::new();
    for raw in words {
        if raw.starts_with('-') {
            return None;
        }
        let low = raw.to_lowercase();
        match low.split('-').collect::<Vec<_>>().as_slice() {
            [one] => parts.push(one.to_string()),
            [tens, unit]
                if look(EN_TENS, tens).is_some()
                    && look(EN_UNITS, unit).is_some_and(|u| (1..=9).contains(&u)) =>
            {
                parts.push(tens.to_string());
                parts.push(unit.to_string());
            }
            _ => return None,
        }
    }
    let (mut group, mut thousands) = (Group::default(), None::<u128>);
    let (mut after_scale, mut and_pending) = (false, false);
    for part in &parts {
        let part = part.as_str();
        if part == "and" {
            if !after_scale {
                return None;
            }
            (after_scale, and_pending) = (false, true);
            continue;
        }
        if let Some(v) = look(EN_UNITS, part) {
            let after_ten = group.tens.is_some();
            if group.closed || group.ones.is_some() || (after_ten && !(1..=9).contains(&v)) {
                return None;
            }
            if v == 0 && parts.len() > 1 {
                return None;
            }
            group.ones = Some(v);
        } else if let Some(v) = look(EN_TENS, part) {
            if group.closed || group.small().is_some() {
                return None;
            }
            group.tens = Some(v);
        } else if let Some(v) = digits(part) {
            if group.small().is_some() || (parts.len() > 1 && v >= 100) {
                return None;
            }
            (group.ones, group.closed) = (Some(v), true);
        } else if part == "hundred" {
            let m = group.small().unwrap_or(1);
            let limit = if thousands.is_some() { 9 } else { 99 };
            if and_pending || group.hundreds.is_some() || !(1..=limit).contains(&m) {
                return None;
            }
            group = Group {
                hundreds: Some(m),
                ..Group::default()
            };
            after_scale = true;
            continue;
        } else if part == "thousand" {
            let v = group.value().unwrap_or(1);
            if and_pending || thousands.is_some() || v == 0 {
                return None;
            }
            (thousands, group) = (Some(v), Group::default());
            after_scale = true;
            continue;
        } else {
            return None;
        }
        (after_scale, and_pending) = (false, false);
    }
    if and_pending {
        return None;
    }
    match (thousands, group.value()) {
        (None, None) => None,
        (t, g) => Some(t.unwrap_or(0) * 1000 + g.unwrap_or(0)),
    }
}

/// One German number word: digits, a unit or ten, a unit from 1 to 9
/// joined to a ten by `und`, or `hundert` with an optional multiplier
/// from 1 to 99 before it and a number below 100 after it.
fn de_word(word: &str) -> Option<u128> {
    let low = word.to_lowercase();
    if let Some(v) = digits(&low)
        .or_else(|| look(DE_UNITS, &low))
        .or_else(|| look(DE_TENS, &low))
    {
        return Some(v);
    }
    if let Some((unit, tens)) = low.split_once("und") {
        if let (Some(u), Some(t)) = (look(DE_UNITS, unit), look(DE_TENS, tens)) {
            return (1..=9).contains(&u).then_some(u + t);
        }
    }
    let (left, right) = low.split_once("hundert")?;
    let hundreds = if left.is_empty() {
        1
    } else {
        de_word(left).filter(|h| (1..=99).contains(h))?
    };
    let rest = if right.is_empty() {
        0
    } else {
        de_word(right).filter(|r| *r < 100)?
    };
    Some(hundreds * 100 + rest)
}

/// A German cardinal: one word, or words that join into one around `und`
/// or `hundert` ("fünf und zwanzig", "zwei hundert dreißig"). A sequence or
/// range ("eins zwei drei", "zehn zwanzig", "drei zehn") is no number, so
/// the span stays as dictated.
fn de_number(words: &[String]) -> Option<u128> {
    match words {
        [] => None,
        [one] => de_word(one),
        _ => {
            let joined = words.concat().to_lowercase();
            let joins = words.iter().any(|w| {
                let w = w.to_lowercase();
                w == "und" || w.contains("hundert")
            });
            joins.then(|| de_word(&joined)).flatten()
        }
    }
}

/// The number in `words` read in `lang` first and the other language
/// second.
fn number(words: &[String], lang: &str) -> Option<u128> {
    if lang == "de" {
        de_number(words).or_else(|| en_number(words))
    } else {
        en_number(words).or_else(|| de_number(words))
    }
}

/// The written form of a span the tagger marked as `kind` (`NUMBER`,
/// `UNIT`, `EMAIL`, `URL`), or `None` when the grammar does not parse it.
pub(crate) fn format_span(kind: &str, words: &[String], lang: &str) -> Option<String> {
    if words.is_empty() {
        return None;
    }
    let low: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let has = |w: &str| low.iter().any(|x| x == w);
    match kind {
        "NUMBER" => {
            if let Some(idx) = low.iter().position(|w| w == "uhr") {
                if let Some(hr) = de_number(&words[..idx]).filter(|h| *h <= 23) {
                    if idx + 1 == words.len() {
                        return Some(format!("{hr:02}:00"));
                    }
                    if let Some(mn) = de_number(&words[idx + 1..]).filter(|m| *m <= 59) {
                        return Some(format!("{hr:02}:{mn:02}"));
                    }
                }
            }
            if low.len() >= 2 && matches!(low[low.len() - 1].as_str(), "o'clock" | "oclock") {
                if let Some(hr) =
                    en_number(&words[..words.len() - 1]).filter(|h| (1..=12).contains(h))
                {
                    return Some(format!("{hr}:00"));
                }
            }
            number(words, lang).map(|v| v.to_string())
        }
        "UNIT" => {
            let last = low.last()?;
            let abbr = UNIT_ABBREV.iter().find(|(w, _)| w == last).map(|(_, a)| *a);
            match (words.len() >= 2, abbr) {
                (true, Some(abbr)) => {
                    let num = number(&words[..words.len() - 1], lang)?;
                    Some(match abbr {
                        "%" => format!("{num}%"),
                        "$" => format!("${num}"),
                        _ => format!("{num} {abbr}"),
                    })
                }
                _ => None,
            }
        }
        "EMAIL" => {
            if !((has("at") || has("ät")) && (has("dot") || has("punkt"))) {
                return None;
            }
            let joined: String = low
                .iter()
                .map(|w| match w.as_str() {
                    "at" | "ät" => "@",
                    "dot" | "punkt" => ".",
                    "dash" | "hyphen" | "minus" | "bindestrich" => "-",
                    "underscore" | "unterstrich" => "_",
                    other => other,
                })
                .collect();
            let (_, domain) = joined.split_once('@')?;
            domain.contains('.').then_some(joined)
        }
        "URL" => {
            if !(has("dot") || has("punkt")) {
                return None;
            }
            let joined: String = low
                .iter()
                .map(|w| match w.as_str() {
                    "dot" | "punkt" => ".",
                    "slash" | "schrägstrich" => "/",
                    "dash" | "hyphen" | "minus" => "-",
                    other => other,
                })
                .collect();
            joined.contains('.').then_some(joined)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(kind: &str, text: &str, lang: &str) -> Option<String> {
        let words: Vec<String> = text.split(' ').map(String::from).collect();
        format_span(kind, &words, lang)
    }

    #[test]
    fn numbers_times_and_units_parse_in_both_languages() {
        assert_eq!(f("NUMBER", "twenty-one", "en").as_deref(), Some("21"));
        assert_eq!(
            f("NUMBER", "two hundred and five", "en").as_deref(),
            Some("205")
        );
        assert_eq!(f("NUMBER", "three thousand", "en").as_deref(), Some("3000"));
        assert_eq!(f("NUMBER", "einundzwanzig", "de").as_deref(), Some("21"));
        assert_eq!(
            f("NUMBER", "dreihundertzwölf", "de").as_deref(),
            Some("312")
        );
        assert_eq!(
            f("NUMBER", "vierzehn Uhr dreißig", "de").as_deref(),
            Some("14:30")
        );
        assert_eq!(f("NUMBER", "neun Uhr", "de").as_deref(), Some("09:00"));
        assert_eq!(f("NUMBER", "three o'clock", "en").as_deref(), Some("3:00"));
        assert_eq!(
            f("UNIT", "fifty milliseconds", "en").as_deref(),
            Some("50 ms")
        );
        assert_eq!(f("UNIT", "zehn Prozent", "de").as_deref(), Some("10%"));
        assert_eq!(f("UNIT", "five dollars", "en").as_deref(), Some("$5"));
        assert_eq!(f("NUMBER", "the", "en"), None);
        assert_eq!(f("NUMBER", "-5", "en"), None);
        assert_eq!(f("NUMBER", "-5", "de"), None);
        assert_eq!(f("UNIT", "-5 milliseconds", "en"), None);
        assert_eq!(f("UNIT", "milliseconds", "en"), None);
    }

    #[test]
    fn a_sequence_or_range_is_never_summed_into_a_number() {
        let n = |text: &str, lang: &str| f("NUMBER", text, lang);
        for (text, want) in [
            ("twenty-one", "21"),
            ("ninety nine", "99"),
            ("one hundred", "100"),
            ("hundred and five", "105"),
            ("nineteen hundred", "1900"),
            ("two thousand and twenty-four", "2024"),
            ("one thousand two hundred thirty four", "1234"),
            ("5 thousand", "5000"),
            ("2024", "2024"),
            ("zero", "0"),
        ] {
            assert_eq!(n(text, "en").as_deref(), Some(want), "{text}");
        }
        for text in [
            "one two three",
            "five-six",
            "five six",
            "ten twenty",
            "twenty thirty",
            "nineteen eighty-four",
            "three oh five",
            "hundred hundred",
            "two hundred three hundred",
            "thousand thousand",
            "one and two",
            "two hundred and",
            "twenty-ten",
            "1 2 3",
            "twenty 5",
        ] {
            assert_eq!(n(text, "en"), None, "{text}");
        }
        for (text, want) in [
            ("fünf und zwanzig", "25"),
            ("zwei hundert dreißig", "230"),
            ("neunzehnhundert", "1900"),
            ("hundertzwei", "102"),
        ] {
            assert_eq!(n(text, "de").as_deref(), Some(want), "{text}");
        }
        for text in [
            "eins zwei drei",
            "zehn zwanzig",
            "drei zehn",
            "hundert hundert",
            "zwei hundert drei hundert",
            "zehnundzwanzig",
            "zwanzig und fünf",
        ] {
            assert_eq!(n(text, "de"), None, "{text}");
        }
        assert_eq!(
            f("UNIT", "five six seconds", "en"),
            None,
            "a range before a unit stays"
        );
    }

    #[test]
    fn addresses_need_their_markers() {
        assert_eq!(
            f("EMAIL", "ada at example dot com", "en").as_deref(),
            Some("ada@example.com")
        );
        assert_eq!(f("EMAIL", "ada at example", "en"), None);
        assert_eq!(
            f("URL", "example dot org slash docs", "en").as_deref(),
            Some("example.org/docs")
        );
        assert_eq!(f("URL", "example org", "en"), None);
        assert_eq!(f("CODE", "x dot y", "en"), None);
    }
}
