//! The doctor's cleanup row: the model `[polish] cleanup_model` names, its
//! readiness and, while it is not on disk, the command that fetches it
//! (ADR 0110, ADR 0111). Polish runs its rules without the model, so the
//! row informs and never makes the report unhealthy.

use serde_json::{Value, json};

use crate::client::Client;

/// The catalogue provider of the cleanup models.
const PROVIDER: &str = "cleanup";

/// The row for the configured model, or `null` when the daemon does not
/// say what is configured.
pub fn facts(client: &Client) -> Value {
    let Some(id) = client
        .call("config.get", json!({ "key": "polish.cleanup_model" }))
        .ok()
        .and_then(|r| r["entries"][0]["value"].as_str().map(str::to_string))
    else {
        return Value::Null;
    };
    let id = id.trim();
    let status = if id.is_empty() {
        None
    } else {
        client
            .call(
                "speech.models.status",
                json!({ "provider": PROVIDER, "model": id }),
            )
            .ok()
    };
    row(id, status.as_ref())
}

/// `status` is the daemon's answer, `None` when it gave none: the state is
/// then `unknown`. An id the catalogue does not list is `unlisted`. The
/// fetch command appears only for a downloadable model that is not whole
/// on disk.
fn row(id: &str, status: Option<&Value>) -> Value {
    if id.is_empty() {
        return json!({ "model": Value::Null, "readiness": "off", "action": Value::Null });
    }
    let found = status.map(|s| {
        s["models"].as_array().and_then(|rows| {
            rows.iter()
                .find(|r| r["provider"] == PROVIDER && r["id"] == id)
                .cloned()
        })
    });
    let (readiness, available) = match &found {
        None => (json!("unknown"), false),
        Some(None) => (json!("unlisted"), false),
        Some(Some(r)) => (r["readiness"].clone(), r["available"] != false),
    };
    let action = (available
        && matches!(
            readiness.as_str(),
            Some("missing" | "partial" | "quarantined")
        ))
    .then(|| fetch_command(id));
    json!({ "model": format!("{PROVIDER}/{id}"), "readiness": readiness, "action": action })
}

/// The command that fetches `id`, safe to paste: an id outside the plain
/// catalogue spelling is quoted for the shell and passed as `--model=`, so
/// a space, a quote or a leading dash stays one argument.
fn fetch_command(id: &str) -> String {
    let plain = id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if plain {
        format!("dettivo speech download --provider {PROVIDER} --model {id}")
    } else {
        let quoted = id.replace('\'', "'\\''");
        format!("dettivo speech download --provider {PROVIDER} --model='{quoted}'")
    }
}

/// The human report's line for the row.
pub fn line(cleanup: &Value) -> String {
    let text = |v: &Value| v.as_str().unwrap_or("unknown").to_string();
    let (model, readiness) = (text(&cleanup["model"]), text(&cleanup["readiness"]));
    match (cleanup["action"].as_str(), readiness.as_str()) {
        (_, "off") => "off ([polish] cleanup_model is empty): Polish runs its rules".into(),
        (Some(action), _) => {
            format!(
                "{model} {readiness}: Polish runs its rules until it is fetched; run `{action}`"
            )
        }
        (None, "unlisted") => format!(
            "{model} is not in the catalogue: Polish runs its rules; set [polish] cleanup_model to a catalogue id, or \"\" for the rules only"
        ),
        (None, "unverified") => {
            format!("{model} unverified: on disk, checked before the tagger first loads it")
        }
        _ if cleanup.is_null() => "unknown".into(),
        _ => format!("{model} {readiness}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(readiness: &str) -> Value {
        json!({"models": [{"provider": "cleanup", "id": "dettivo-cleanup-v1", "readiness": readiness, "available": true}]})
    }

    #[test]
    fn the_row_names_the_fetch_command_until_the_model_is_ready() {
        let missing = row("dettivo-cleanup-v1", Some(&status("missing")));
        assert_eq!(
            line(&missing),
            "cleanup/dettivo-cleanup-v1 missing: Polish runs its rules until it is fetched; \
             run `dettivo speech download --provider cleanup --model dettivo-cleanup-v1`"
        );
        let ready = row("dettivo-cleanup-v1", Some(&status("ready")));
        assert!(ready["action"].is_null());
        assert_eq!(line(&ready), "cleanup/dettivo-cleanup-v1 ready");
        let partial = row("dettivo-cleanup-v1", Some(&status("partial")));
        assert!(line(&partial).contains("run `dettivo speech download"));
        let unverified = row("dettivo-cleanup-v1", Some(&status("unverified")));
        assert!(line(&unverified).contains("checked before the tagger"));
        let off = row("", None);
        assert_eq!(
            line(&off),
            "off ([polish] cleanup_model is empty): Polish runs its rules"
        );
        assert_eq!(line(&Value::Null), "unknown");
    }

    #[test]
    fn no_command_is_printed_for_a_state_doctor_cannot_confirm() {
        let unknown = row("dettivo-cleanup-v1", None);
        assert_eq!(unknown["readiness"], "unknown");
        assert!(unknown["action"].is_null());
        assert_eq!(line(&unknown), "cleanup/dettivo-cleanup-v1 unknown");
        let unlisted = row("gone-v0", Some(&json!({"models": []})));
        assert_eq!(unlisted["readiness"], "unlisted");
        assert!(unlisted["action"].is_null());
        assert!(line(&unlisted).contains("is not in the catalogue"));
        let mut withdrawn = status("missing");
        withdrawn["models"][0]["available"] = json!(false);
        assert!(row("dettivo-cleanup-v1", Some(&withdrawn))["action"].is_null());
    }

    #[test]
    fn an_unusual_id_stays_one_argument_in_the_command() {
        assert_eq!(
            fetch_command("cleanup preview"),
            "dettivo speech download --provider cleanup --model='cleanup preview'"
        );
        assert_eq!(
            fetch_command("-x"),
            "dettivo speech download --provider cleanup --model='-x'"
        );
        assert_eq!(
            fetch_command("it's$(id)"),
            "dettivo speech download --provider cleanup --model='it'\\''s$(id)'"
        );
    }
}
