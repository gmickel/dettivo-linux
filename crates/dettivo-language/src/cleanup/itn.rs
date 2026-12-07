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

fn en_number(words: &[String]) -> Option<u128> {
    let (mut total, mut current, mut matched) = (0u128, 0u128, false);
    for raw in words {
        // A hyphen joins number words ("twenty-one"); a leading one is a
        // sign this grammar does not write, so "-5" stays as dictated.
        if raw.starts_with('-') {
            return None;
        }
        for part in raw.to_lowercase().replace('-', " ").split_whitespace() {
            if part == "and" {
                continue;
            }
            if let Some(v) = look(EN_UNITS, part).or_else(|| look(EN_TENS, part)) {
                current = current.checked_add(v)?;
            } else if part == "hundred" {
                current = current.max(1).checked_mul(100)?;
            } else if part == "thousand" {
                total = total.checked_add(current.max(1).checked_mul(1000)?)?;
                current = 0;
            } else if let Some(v) = digits(part) {
                current = current.checked_add(v)?;
            } else {
                return None;
            }
            matched = true;
        }
    }
    matched.then(|| total.checked_add(current)).flatten()
}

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
            return Some(u + t);
        }
    }
    let (left, right) = low.split_once("hundert")?;
    let hundreds = if left.is_empty() {
        1
    } else {
        look(DE_UNITS, left)?
    };
    let rest = if right.is_empty() { 0 } else { de_word(right)? };
    hundreds.checked_mul(100)?.checked_add(rest)
}

fn de_number(words: &[String]) -> Option<u128> {
    match words {
        [] => None,
        [one] => de_word(one),
        _ => words
            .iter()
            .try_fold(0u128, |acc, w| acc.checked_add(de_word(w)?)),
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
