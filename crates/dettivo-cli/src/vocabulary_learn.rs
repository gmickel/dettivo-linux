//! `dettivo vocabulary learn --heard <what the engine wrote> --term <what
//! you said>` (ADR 0108): teaches a correction in one call. The heard words
//! join the term's `sounds_like` in `[dictation] vocabulary`, and a term the
//! vocabulary lacks is added with them, through `config.vocabulary.add`
//! with `extend` (ADR 0101): the daemon writes under its edit lock, keeps
//! every comment, skips a spelling the entry already lists and refuses one
//! that would break a limit. The next take hears the change.

use serde_json::{Value, json};

use crate::Cli;
use crate::client::Client;
use crate::exit::{Exit, Failure};

/// Teaches that the engine writes `heard` where `term` was said.
pub fn run(cli: &Cli, client: &Client, heard: &str, term: &str) -> Result<(), Failure> {
    let entry = entry(heard, term).map_err(|m| Failure::new(Exit::InvalidArgs, m))?;
    let params = json!({ "entries": [entry], "extend": true });
    let result = client
        .call("config.vocabulary.add", params)
        .map_err(|mut failure| {
            if let Some(why) = refusal(&failure) {
                failure.message = format!("nothing was written: {why}");
            }
            failure
        })?;
    if cli.quiet {
    } else if cli.json {
        println!("{result}");
    } else {
        print!("{}", report(&result, heard.trim(), term.trim()));
    }
    Ok(())
}

/// The entry the daemon is asked to add or extend, or why there is
/// nothing to teach.
pub fn entry(heard: &str, term: &str) -> Result<Value, String> {
    let (heard, term) = (heard.trim(), term.trim());
    if heard.is_empty() || term.is_empty() {
        return Err("--heard and --term both need words".into());
    }
    if heard.to_lowercase() == term.to_lowercase() {
        return Err(format!(
            "nothing to teach: {heard:?} is the term itself; the engine already writes it"
        ));
    }
    Ok(json!({ "term": term, "sounds_like": [heard] }))
}

/// The limit the daemon named for the entry, when it refused it.
fn refusal(failure: &Failure) -> Option<String> {
    let refused = failure.rpc.as_ref()?.data.details.0.get("refused")?;
    Some(refused.get(0)?.get("message")?.as_str()?.to_string())
}

/// The human line for a `config.vocabulary.add` result.
pub fn report(result: &Value, heard: &str, term: &str) -> String {
    let has = |key: &str| result[key].as_array().is_some_and(|a| !a.is_empty());
    if has("added") {
        format!("added {term} to dictation.vocabulary; it sounds like {heard}\n")
    } else if has("extended") {
        format!("{term} now also sounds like {heard}\n")
    } else {
        format!("{term} already sounds like {heard}; nothing written\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_correction_becomes_a_term_with_its_heard_spelling() {
        assert_eq!(
            entry(" clay ", "Clef").unwrap(),
            json!({"term": "Clef", "sounds_like": ["clay"]})
        );
        assert!(entry("", "Clef").is_err());
        assert!(entry("clay", "  ").is_err());
        assert!(
            entry("clef", "Clef")
                .unwrap_err()
                .starts_with("nothing to teach")
        );
    }

    #[test]
    fn the_report_names_what_changed() {
        let r = |added: &[u64], extended: &[u64]| {
            report(
                &json!({"added": added, "extended": extended, "skipped": []}),
                "clay",
                "Clef",
            )
        };
        assert_eq!(
            r(&[0], &[]),
            "added Clef to dictation.vocabulary; it sounds like clay\n"
        );
        assert_eq!(r(&[], &[0]), "Clef now also sounds like clay\n");
        assert_eq!(
            r(&[], &[]),
            "Clef already sounds like clay; nothing written\n"
        );
    }
}
