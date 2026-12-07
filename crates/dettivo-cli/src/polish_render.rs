//! Human rendering for `polish.*` and `llm.*` CLI results.

use serde_json::Value;

/// The human rendering of a `polish.*` or `llm.*` result: one line per
/// row, and for `polish.test` the layers in the order they ran.
pub fn render(method: &str, result: &Value) -> Option<String> {
    let mut out = String::new();
    match method {
        "polish.test" => {
            for (label, key) in [
                ("raw     ", "raw"),
                ("polished", "polished"),
                ("enhanced", "enhanced"),
            ] {
                if let Some(text) = result[key].as_str() {
                    out.push_str(&format!("{label}  {text}\n"));
                }
            }
            out.push_str(&format!(
                "inserted  {}\n",
                result["output"].as_str().unwrap_or_default()
            ));
            if let Some(host) = result["browser_host"].as_str() {
                out.push_str(&format!("host      {host}\n"));
            }
            if let Some(preset) = result["resolved_preset"].as_str() {
                out.push_str(&format!("preset    {preset}\n"));
            }
            if let Some(kind) = result["notice"]["kind"].as_str() {
                out.push_str(&format!(
                    "notice    {kind}: {}\n",
                    result["notice"]["reason"].as_str().unwrap_or_default()
                ));
            }
            out.push_str(&format!(
                "model     {}  policy {}\n",
                result["model"].as_str().unwrap_or_default(),
                result["policy_hash"].as_str().unwrap_or("-")
            ));
        }
        "polish.rules.list" => {
            for rule in result["rules"].as_array()? {
                out.push_str(&format!(
                    "{}  {:<24} {}  {}\n",
                    if rule["enabled"] == Value::Bool(true) {
                        "on "
                    } else {
                        "off"
                    },
                    rule["name"].as_str().unwrap_or_default(),
                    rule["rule_id"].as_str().unwrap_or_default(),
                    rule["content"].as_str().unwrap_or_default(),
                ));
            }
        }
        "polish.presets.list" => {
            for preset in result["presets"].as_array()? {
                out.push_str(&format!(
                    "{:<10} {}\n",
                    preset["id"].as_str().unwrap_or_default(),
                    preset["display_name"].as_str().unwrap_or_default(),
                ));
            }
        }
        "polish.apps.list" => {
            for mapping in result["mappings"].as_array()? {
                out.push_str(&format!(
                    "{:<32} {}\n",
                    mapping["bundle_id"].as_str().unwrap_or_default(),
                    mapping["preset"].as_str().unwrap_or_default(),
                ));
            }
        }
        "polish.sites.list" => {
            for mapping in result["sites"].as_array()? {
                out.push_str(&format!(
                    "{:<32} {}\n",
                    mapping["site"].as_str().unwrap_or_default(),
                    mapping["preset"].as_str().unwrap_or_default(),
                ));
            }
        }
        "llm.providers.list" => {
            for provider in result["providers"].as_array()? {
                out.push_str(&format!(
                    "{}  {:<18} {:<24} {}\n",
                    if provider["available"] == Value::Bool(true) {
                        "up  "
                    } else {
                        "down"
                    },
                    provider["id"].as_str().unwrap_or_default(),
                    provider["model"].as_str().unwrap_or_default(),
                    provider["hint"]
                        .as_str()
                        .unwrap_or_else(|| provider["detail"].as_str().unwrap_or_default()),
                ));
            }
            if let Some(selected) = result["selected"].as_str() {
                out.push_str(&format!("selected  {selected}\n"));
            }
        }
        "llm.models.status" => {
            for m in result["models"].as_array()? {
                out.push_str(&format!(
                    "{:<12} {:<26} {}{}{}\n",
                    m["readiness"].as_str().unwrap_or_default(),
                    m["id"].as_str().unwrap_or_default(),
                    m["display_name"].as_str().unwrap_or_default(),
                    if m["source"] == "sideload" {
                        "  (sideload)"
                    } else {
                        ""
                    },
                    if m["is_selected"] == Value::Bool(true) {
                        "  (selected)"
                    } else {
                        ""
                    },
                ));
                if let Some(error) = m["manifest_error"].as_str() {
                    out.push_str(&format!("             manifest: {error}\n"));
                }
            }
            out.push_str(&format!(
                "selected  {}  analysis {}  under {}\n",
                result["selected"].as_str().unwrap_or_default(),
                result["analysis_model"].as_str().unwrap_or_default(),
                result["models_dir"].as_str().unwrap_or_default(),
            ));
            if let Some(key) = result["polish_experiment"]
                .as_str()
                .filter(|k| !k.is_empty())
            {
                out.push_str(&format!(
                    "experiment  {key} (dettivo llm experiment status)\n"
                ));
            }
        }
        crate::experiment::STATUS_METHOD => out.push_str(&crate::experiment::render(result)),
        "llm.engine.status" => {
            let state = if result["degraded"] == Value::Bool(true) {
                format!("DEGRADED after {} crashes", result["crashes"])
            } else if result["running"] == Value::Bool(true) {
                format!(
                    "running{} on {}{}",
                    if result["busy"] == Value::Bool(true) {
                        " (busy)"
                    } else {
                        ""
                    },
                    result["backend"].as_str().unwrap_or("-"),
                    result["memory_bytes"]
                        .as_u64()
                        .map(|b| format!(", {} MiB on the device", b >> 20))
                        .unwrap_or_default()
                )
            } else if result["path"].is_string() {
                "found, not running".to_string()
            } else {
                "NOT FOUND".to_string()
            };
            out.push_str(&format!(
                "engine    {} {state}\nidle      unloaded after {} s\n",
                result["binary"].as_str().unwrap_or_default(),
                result["idle_seconds"]
            ));
            if let Some(reason) = result["reason"].as_str() {
                out.push_str(&format!("reason    {reason}\n"));
            }
            if let Some(lora) = result["lora"].as_str() {
                out.push_str(&format!("lora      {lora}\n"));
            }
        }
        "llm.endpoints.list" => {
            for endpoint in result["endpoints"].as_array()? {
                out.push_str(&format!(
                    "{}  {}\n",
                    if endpoint["loopback"] == Value::Bool(true) {
                        "local "
                    } else {
                        "remote"
                    },
                    endpoint["url"].as_str().unwrap_or_default(),
                ));
            }
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_test_verb_prints_every_layer_it_ran() {
        let text = render(
            "polish.test",
            &json!({
                "raw": "Um update readme",
                "polished": "Update readme.",
                "output": "Update readme.",
                "model": "deterministic",
                "policy_hash": "7df425f2",
                "browser_host": "mail.google.com",
                "resolved_preset": "email",
                "applied_rules": []
            }),
        )
        .unwrap();
        assert!(text.contains("raw       Um update readme"), "{text}");
        assert!(text.contains("inserted  Update readme."), "{text}");
        assert!(text.contains("host      mail.google.com"), "{text}");
        assert!(text.contains("preset    email"), "{text}");
        assert!(text.contains("policy 7df425f2"), "{text}");
        assert!(!text.contains("enhanced"), "{text}");
    }

    #[test]
    fn sites_list_renders_host_and_preset() {
        let text = render(
            "polish.sites.list",
            &json!({"sites": [{"site": "mail.google.com", "preset": "email"}]}),
        )
        .unwrap();
        assert!(text.contains("mail.google.com"), "{text}");
        assert!(text.contains("email"), "{text}");
    }

    #[test]
    fn a_fallback_prints_the_notice_and_a_provider_prints_its_hint() {
        let text = render(
            "polish.test",
            &json!({
                "raw": "a", "polished": "A.", "output": "A.", "model": "deterministic",
                "notice": {"kind": "provider_unavailable", "reason": "nothing answered"},
                "applied_rules": []
            }),
        )
        .unwrap();
        assert!(
            text.contains("notice    provider_unavailable: nothing answered"),
            "{text}"
        );
        let text = render(
            "llm.providers.list",
            &json!({"providers": [
                {"id": "ollama", "model": "qwen3:4b", "available": false,
                 "detail": "nothing answered", "hint": "ollama pull qwen3:4b"}
            ]}),
        )
        .unwrap();
        assert!(text.contains("down  ollama"), "{text}");
        assert!(text.contains("ollama pull qwen3:4b"), "{text}");
    }

    #[test]
    fn a_method_without_a_rendering_falls_back_to_json() {
        assert_eq!(render("system.ping", &json!({})), None);
    }
}
