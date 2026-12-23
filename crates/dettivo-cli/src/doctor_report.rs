//! Concise readiness rows and probe failures for `dettivo doctor`.

use serde_json::Value;

/// Renders the machine snapshot without repeating the detailed JSON payloads.
pub fn human(report: &Value) -> String {
    let mut out = String::new();
    let mut row = |name: &str, text: String| {
        if name.starts_with("-- ") {
            out.push_str(&format!("{name} {text}\n"));
        } else {
            out.push_str(&format!("{name:<9} {text}\n"));
        }
    };
    row("-- desktop", "--".into());
    row(
        "socket",
        format!(
            "{} ({})",
            show(&report["socket"]["path"]),
            if report["socket"]["exists"] == true {
                "present"
            } else {
                "missing"
            }
        ),
    );
    row(
        "service",
        format!(
            "dettivod.socket {}, dettivod.service {}",
            show(&report["service"]["socket_unit"]["active"]),
            show(&report["service"]["service_unit"]["active"])
        ),
    );
    row(
        "session",
        format!(
            "{} on {}",
            show(&report["compositor"]["name"]),
            show(&report["session_type"])
        ),
    );
    row(
        "portals",
        if report["portals"]["available"] == true {
            "available".into()
        } else {
            format!("not available: {}", show(&report["portals"]["reason"]))
        },
    );
    row(
        "audio",
        if report["audio"]["pipewire"] == true {
            "PipeWire ready".into()
        } else {
            "capture unavailable".into()
        },
    );
    row("microphone ready", microphone_ready(&report["audio"]));
    if report["call_detection"].is_object() {
        let cd = &report["call_detection"];
        let state = if cd["active"] == true {
            "active"
        } else {
            "inactive"
        };
        let (mode, eff) = (show(&cd["mode"]), show(&cd["effective_mode"]));
        let text = if eff != mode {
            format!("{state}, mode {mode} (effective {eff}, disclosure pending)")
        } else {
            format!("{state}, mode {mode}")
        };
        row("calls", text);
    }
    row("-- daemon", "--".into());
    row(
        "daemon",
        if report["daemon"]["reachable"] == true {
            format!(
                "reachable, version {}, health {}",
                show(&report["daemon"]["version"]["app_version"]),
                show(&report["daemon"]["health"]["ok"])
            )
        } else {
            format!("unreachable: {}", show(&report["daemon"]["error"]))
        },
    );
    if let Some(probes) = report["daemon"]["probes"].as_object() {
        for (method, probe) in probes {
            row(
                "probe",
                format!(
                    "{method}: {}: {}",
                    show(&probe["state"]),
                    show(&probe["error"]["message"])
                ),
            );
        }
    }
    row(
        "config",
        match report["config"]["ok"] {
            Value::Bool(true) => "valid".into(),
            Value::Bool(false) => format!(
                "INVALID\n{}",
                crate::output::human("config.validate", &report["config"])
            ),
            _ => format!("unknown: {}", show(&report["config"]["note"])),
        },
    );
    row(
        "tier",
        format!(
            "{}: {}",
            show(&report["tier"]["tier"]),
            show(&report["tier"]["reason"])
        ),
    );
    row(
        "platform",
        format!(
            "{} on {}",
            show(&report["platform"]["os"]),
            show(&report["platform"]["compositor"])
        ),
    );
    row("-- insertion and hotkeys", "--".into());
    row("backend", show(&report["platform"]["insertion_backend"]));
    if let Some(backends) = report["insertion"]["backends"].as_array() {
        for backend in backends {
            row(
                "backend",
                format!(
                    "{}: {}{}",
                    show(&backend["name"]),
                    if backend["available"] == true {
                        "ready"
                    } else {
                        "unavailable"
                    },
                    backend["reason"]
                        .as_str()
                        .map(|reason| format!(": {reason}"))
                        .unwrap_or_default()
                ),
            );
        }
    }
    if report["insertion"]["compositor"].is_object() {
        row(
            "compositor",
            compositor_row(&report["insertion"]["compositor"]),
        );
    }
    if report["hotkeys"].is_object() {
        for line in crate::output::hotkeys_lines(&report["hotkeys"]).lines() {
            row("hotkeys", line.into());
        }
    }
    if report["snippet"]["main_config"].is_object() {
        let text = crate::setup::check_line(&report["snippet"]);
        row(
            "snippet",
            text.trim_start_matches("snippet   ").trim_end().into(),
        );
    }
    row("-- engines and models", "--".into());
    if let Some(engines) = report["engines"].as_array() {
        for engine in engines {
            row(
                "engine",
                format!("{} {}", show(&engine["binary"]), engine_state(engine)),
            );
        }
    } else {
        row("engine", "not reported".into());
    }
    for line in probe_lines(report) {
        row("probe", line);
    }
    row(
        "models",
        format!(
            "{} ready, {} quarantined; selected {}/{} {}",
            show(&report["models"]["ready"]),
            show(&report["models"]["quarantined"]),
            show(&report["models"]["selected"]["provider"]),
            show(&report["models"]["selected"]["id"]),
            show(&report["models"]["selected"]["readiness"])
        ),
    );
    let vad = &report["models"]["vad"];
    row(
        "voice gate",
        match (vad["action"].as_str(), vad["readiness"].as_str()) {
            (Some(action), _) => format!(
                "{} {}: dictation gates on level alone; run `{action}`",
                show(&vad["model"]),
                show(&vad["readiness"])
            ),
            (None, Some("unverified")) => format!(
                "{} unverified: on disk, checked before the voice gate first uses it",
                show(&vad["model"])
            ),
            (None, _) => format!("{} {}", show(&vad["model"]), show(&vad["readiness"])),
        },
    );
    row("cleanup", crate::doctor_cleanup::line(&report["cleanup"]));
    row(
        "llm",
        format!(
            "provider {}; model {} {}; {}",
            show(&report["llm"]["selected_provider"]),
            show(&report["llm"]["model"]),
            show(&report["llm"]["model_readiness"]),
            engine_state(&report["llm"]["engine"])
        ),
    );
    row(
        "diarize",
        format!(
            "model {} {}; {}",
            show(&report["diarization"]["model"]),
            show(&report["diarization"]["model_readiness"]),
            engine_state(&report["diarization"]["engine"])
        ),
    );
    row("-- clients", "--".into());
    row(
        "history",
        format!(
            "{} items in {} ({})",
            show(&report["history"]["item_count"]),
            show(&report["history"]["path"]),
            show(&report["history"]["last_migration"])
        ),
    );
    row(
        "osd",
        if report["osd"]["host"] == "disabled" {
            format!("disabled: {}", show(&report["osd"]["notice"]))
        } else {
            show(&report["osd"]["host"])
        },
    );
    row(
        "app",
        if report["app"]["running"] == true {
            format!(
                "renderer {} ({})",
                show(&report["app"]["renderer"]),
                show(&report["app"]["renderer_reason"])
            )
        } else {
            "not running".into()
        },
    );
    row(
        "rest",
        format!(
            "enabled {}, {}:{}",
            show(&report["rest"]["enabled"]),
            show(&report["rest"]["bind"]),
            show(&report["rest"]["port"])
        ),
    );
    row(
        "mcp",
        format!(
            "{}: {} tools",
            show(&report["mcp"]["server"]["name"]),
            show(&report["mcp"]["tools"])
        ),
    );
    let env: Vec<_> = report["environment"]
        .as_object()
        .into_iter()
        .flat_map(|env| env.iter())
        .filter(|(_, value)| **value == true)
        .map(|(key, _)| key.as_str())
        .collect();
    row(
        "env",
        if env.is_empty() {
            "no DETTIVO_* overrides".into()
        } else {
            env.join(", ")
        },
    );
    out.push_str(&crate::omarchy_check::doctor_line(&report["omarchy"]));
    out
}

/// The always-ready microphone's row (ADR 0092): a capture that could
/// not open is named here, never as a failed dictation. A press opens the
/// microphone itself only while PipeWire is there. An open or waiting ring
/// says whether a screen lock closes it.
fn microphone_ready(audio: &Value) -> String {
    let ready = &audio["microphone_ready"];
    let lock = match ready["lock_signal"].as_str() {
        Some("compositor") => "closes when the screen locks",
        Some("logind") => "closes on a lock only where the locker sets logind's LockedHint",
        _ => "no lock signal: stays open while the screen is locked",
    };
    match ready["state"].as_str() {
        Some("off") | None => "off ([audio] keep_microphone_ready)".into(),
        Some("open") => format!("open: takes start 450 ms before the press; {lock}"),
        Some("closed") => format!("closed: {}; {lock}", show(&ready["reason"])),
        Some(_) if audio["pipewire"] != true => format!("failed: {}", show(&ready["reason"])),
        Some(_) => format!(
            "failed: {}; dictation opens the microphone on press",
            show(&ready["reason"])
        ),
    }
}

/// The Hyprland instance the daemon talks to, and whether the signature
/// in its environment is stale (fn-91) or names another display's instance.
fn compositor_row(instance: &Value) -> String {
    let environment = show(&instance["environment_signature"]);
    match instance["signature"].as_str() {
        None => format!(
            "no Hyprland instance answers for this display (the environment names {environment})"
        ),
        Some(live) if instance["environment_other_display"] == true => format!(
            "Hyprland instance {live}; the environment's {environment} belongs to another display"
        ),
        Some(live) if instance["environment_stale"] == true => format!(
            "Hyprland instance {live}; the environment's {environment} is stale (the compositor restarted)"
        ),
        Some(live) => format!("Hyprland instance {live}"),
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "unknown".into(),
        other => other.to_string(),
    }
}

fn engine_state(engine: &Value) -> String {
    if engine.is_null() {
        "unknown".into()
    } else if engine["degraded"] == true {
        format!("DEGRADED after {} crashes", show(&engine["crashes"]))
    } else if engine["running"] == true {
        let device = match (
            engine["device_name"].as_str(),
            engine["device_kind"].as_str(),
        ) {
            (Some(name), Some(kind)) => format!(" ({name}, {kind})"),
            (Some(name), None) => format!(" ({name})"),
            (None, Some(kind)) if kind != "cpu" => format!(" ({kind})"),
            _ => String::new(),
        };
        let reason = engine["reason"].as_str().unwrap_or_default();
        let note = if reason.contains("auto probe") {
            format!("; {reason}")
        } else if engine["device_kind"].as_str() == Some("integrated")
            && engine["backend"].as_str() == Some("vulkan")
        {
            let key = engine["binary"]
                .as_str()
                .map(config_section_for)
                .unwrap_or("whisper");
            format!(
                "; hint: integrated GPU under auto — set [engines.{key}] backend = \"cpu\" if CPU is faster"
            )
        } else {
            String::new()
        };
        format!(
            "running on {}{device}, {}{note}",
            show(&engine["backend"]),
            crate::speech_lines::warmth(engine)
        )
    } else if engine["path"].is_string() {
        "ready, not running".into()
    } else {
        "not found".into()
    }
}

fn config_section_for(binary: &str) -> &'static str {
    match binary {
        "dettivo-engine-parakeet" => "parakeet",
        "dettivo-engine-llm" => "llm",
        "dettivo-engine-nemotron" | "dettivo-engine-diarize" => "diarize",
        _ => "whisper",
    }
}

fn probe_lines(report: &Value) -> Vec<String> {
    let probe = &report["backend_probe"];
    if !probe.is_object() {
        return Vec::new();
    }
    let cache_path = show(&probe["cache_path"]);
    let entries = probe["entries"].as_array();
    let has_entries = entries.is_some_and(|e| !e.is_empty());
    let any_integrated = report["engines"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|r| r["device_kind"] == "integrated"))
        || report["llm"]["engine"]["device_kind"] == "integrated";
    if !has_entries && !any_integrated {
        return Vec::new();
    }
    let mut lines = Vec::new();
    if let Some(entries) = entries {
        for e in entries {
            let cpu_ms = e["cpu_ms"].as_f64().unwrap_or(0.0).round() as u64;
            let vk_ms = e["vulkan_ms"].as_f64().unwrap_or(0.0).round() as u64;
            lines.push(format!(
                "{} -> {} ({cpu_ms} ms CPU vs {vk_ms} ms Vulkan on {})",
                show(&e["engine"]),
                show(&e["winner"]),
                show(&e["device_name"])
            ));
        }
    }
    lines.push(format!("cache {cache_path} (remove to re-probe)"));
    lines
}

#[cfg(test)]
#[path = "doctor_report_tests.rs"]
mod tests;
