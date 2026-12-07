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
        ("200 thousand", "200000"),
        ("999 thousand", "999000"),
        ("two thousand 500", "2500"),
        ("two thousand and 500", "2500"),
        ("2 thousand 999", "2999"),
        ("two hundred 5", "205"),
        ("12 hundred", "1200"),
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
        "100 200",
        "200 hundred",
        "two hundred 500",
        "two thousand 1000",
        "1000 thousand",
        "200 five",
        "500 twenty",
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
