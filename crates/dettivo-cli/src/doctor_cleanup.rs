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
        Value::Null
    } else {
        client
            .call(
                "speech.models.status",
                json!({ "provider": PROVIDER, "model": id }),
            )
            .unwrap_or(Value::Null)
    };
    row(id, &status)
}

fn row(id: &str, status: &Value) -> Value {
    if id.is_empty() {
        return json!({ "model": Value::Null, "readiness": "off", "action": Value::Null });
    }
    let readiness = status["models"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|r| r["provider"] == PROVIDER && r["id"] == id)
        })
        .map_or_else(|| json!("missing"), |r| r["readiness"].clone());
    let action = matches!(
        readiness.as_str(),
        Some("missing" | "partial" | "quarantined")
    )
    .then(|| format!("dettivo speech download --provider {PROVIDER} --model {id}"));
    json!({ "model": format!("{PROVIDER}/{id}"), "readiness": readiness, "action": action })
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

    #[test]
    fn the_row_names_the_fetch_command_until_the_model_is_ready() {
        let status = |readiness: &str| json!({"models": [{"provider": "cleanup", "id": "dettivo-cleanup-v1", "readiness": readiness}]});
        let missing = row("dettivo-cleanup-v1", &Value::Null);
        assert_eq!(missing["readiness"], "missing");
        assert_eq!(
            line(&missing),
            "cleanup/dettivo-cleanup-v1 missing: Polish runs its rules until it is fetched; \
             run `dettivo speech download --provider cleanup --model dettivo-cleanup-v1`"
        );
        let ready = row("dettivo-cleanup-v1", &status("ready"));
        assert!(ready["action"].is_null());
        assert_eq!(line(&ready), "cleanup/dettivo-cleanup-v1 ready");
        let partial = row("dettivo-cleanup-v1", &status("partial"));
        assert!(line(&partial).contains("run `dettivo speech download"));
        let unverified = row("dettivo-cleanup-v1", &status("unverified"));
        assert!(line(&unverified).contains("checked before the tagger"));
        let off = row("", &Value::Null);
        assert_eq!(
            line(&off),
            "off ([polish] cleanup_model is empty): Polish runs its rules"
        );
        assert_eq!(line(&Value::Null), "unknown");
    }
}
