//! Machine-local checks and stable doctor JSON mapped from daemon diagnostics.
//! Required probes must succeed; unknown or failed probes make the report fail.

use std::cell::RefCell;
use std::process::Command;

use serde_json::{Map, Value, json};

use crate::client::{Client, SOCKET_UNIT};
use crate::exit::{Exit, Failure};
use crate::{Cli, output};

/// Runs the report.
pub fn run(cli: &Cli, client: &Client) -> Result<(), Failure> {
    let mut report = Map::new();
    let mut healthy = true;

    let diagnostics = client.call("system.diagnostics", json!({}));
    let failed_probes = RefCell::new(Map::new());
    let probe = |method: &str| -> Result<Value, Failure> {
        let probe = match &diagnostics {
            Ok(snapshot) => snapshot["probes"].get(method).cloned().unwrap_or_else(|| {
                json!({"state": "unknown", "result": null, "error": {"message": "probe missing from diagnostics"}})
            }),
            Err(failure) => json!({"state": "unknown", "result": null, "error": {
                "message": failure.message, "exit_code": failure.exit.number(), "rpc": failure.rpc,
            }}),
        };
        if probe["state"] == "success" && !probe["result"].is_null() {
            return Ok(probe["result"].clone());
        }
        failed_probes
            .borrow_mut()
            .insert(method.into(), probe.clone());
        let error = probe["error"].clone();
        Err(serde_json::from_value(error.clone())
            .map(Failure::rpc)
            .unwrap_or_else(|_| {
                Failure::new(
                    Exit::Failure,
                    error["message"].as_str().unwrap_or("probe outcome unknown"),
                )
            }))
    };

    let socket_exists = client.socket.exists();
    report.insert(
        "socket".into(),
        json!({
            "path": client.socket.to_string_lossy(),
            "exists": socket_exists,
            "override": std::env::var_os("DETTIVO_IPC_SOCKET").is_some() || cli.socket.is_some(),
        }),
    );
    report.insert("service".into(), service_facts());
    let session = session_facts(|k| std::env::var(k).ok());

    let daemon = match probe("system.version") {
        Ok(version) => {
            let health = probe("system.health").unwrap_or(Value::Null);
            let caps = probe("system.capabilities").unwrap_or(Value::Null);
            if health.get("ok") != Some(&Value::Bool(true)) {
                healthy = false;
            }
            let platform = caps.get("platform").cloned().unwrap_or(Value::Null);
            report.insert(
                "compositor".into(),
                json!({ "name": platform["compositor"], "source": "daemon" }),
            );
            report.insert("session_type".into(), platform["session"].clone());
            report.insert(
                "tier".into(),
                json!({ "tier": platform["tier"], "reason": platform["tier_reason"] }),
            );
            report.insert(
                "auth".into(),
                caps.get("auth").cloned().unwrap_or(Value::Null),
            );
            let mut rest = caps.get("rest").cloned().unwrap_or(Value::Null);
            if let Some(obj) = rest.as_object_mut() {
                let source = if cli.token.is_some() || cli.token_file.is_some() {
                    Some("flag".to_string())
                } else {
                    dettivo_rest::auth::resolve_token().map(|(_, o)| o.as_str().to_string())
                };
                obj.insert("token_source".into(), json!(source));
                obj.insert(
                    "token_required".into(),
                    caps["auth"]["rest_token_required"].clone(),
                );
            }
            report.insert("rest".into(), rest);
            report.insert(
                "insertion".into(),
                probe("insert.target").unwrap_or(Value::Null),
            );
            let hotkeys = probe("hotkeys.status").unwrap_or(Value::Null);
            let home = crate::setup::config_home(|k| std::env::var_os(k));
            let snippet = crate::setup::detect(platform["compositor"].as_str(), &home)
                .map(|c| crate::setup::check(c, &home))
                .unwrap_or(json!({ "compositor": null }));
            report.insert("hotkeys".into(), hotkeys);
            report.insert("snippet".into(), snippet);
            report.insert("platform".into(), platform);
            report.insert("mcp".into(), mcp_facts(&caps));
            json!({ "reachable": true, "version": version, "health": health })
        }
        Err(f) => {
            healthy = false;
            for (key, value) in [
                (
                    "compositor",
                    json!({ "name": session["compositor"], "source": "environment" }),
                ),
                ("session_type", session["session"].clone()),
                ("tier", json!({ "tier": null, "reason": null })),
                ("auth", Value::Null),
                ("rest", Value::Null),
                ("insertion", Value::Null),
                ("hotkeys", Value::Null),
                ("snippet", json!({ "compositor": null })),
                ("platform", Value::Null),
                ("mcp", Value::Null),
            ] {
                report.insert(key.into(), value);
            }
            json!({ "reachable": false, "error": f.message })
        }
    };
    report.insert("daemon".into(), daemon);
    report.insert("portals".into(), portal_facts());
    report.insert(
        "audio".into(),
        probe("audio.devices").unwrap_or(Value::Null),
    );
    report.insert(
        "call_detection".into(),
        probe("meetings.auto.status").unwrap_or(Value::Null),
    );

    let config = match probe("config.validate") {
        Ok(v) => {
            if v.get("ok") != Some(&Value::Bool(true)) {
                healthy = false;
            }
            v
        }
        Err(f) => json!({ "ok": Value::Null, "note": f.message }),
    };
    report.insert("config".into(), config);
    let (engines, daemon_probe_cache) = match probe("speech.engines") {
        Ok(v) => {
            let degraded = v["engines"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["degraded"] == Value::Bool(true)));
            if degraded {
                healthy = false;
            }
            (
                v["engines"].clone(),
                v["probe_cache_path"].as_str().map(str::to_string),
            )
        }
        Err(_) => (Value::Null, None),
    };
    report.insert("engines".into(), engines);
    report.insert(
        "models".into(),
        probe("speech.models.status")
            .map(|v| models_facts(&v))
            .unwrap_or(Value::Null),
    );
    let llm = match probe("llm.providers.list") {
        Ok(providers) => {
            let engine = probe("llm.engine.status").unwrap_or(Value::Null);
            if engine["degraded"] == Value::Bool(true) {
                healthy = false;
            }
            let models = probe("llm.models.status").unwrap_or(Value::Null);
            llm_facts(&providers, engine, &models)
        }
        Err(_) => Value::Null,
    };
    report.insert("llm".into(), llm);
    let diarization = match probe("speech.models.status") {
        Ok(_) => crate::doctor_diarization::facts(&report["engines"], client),
        Err(_) => Value::Null,
    };
    report.insert("diarization".into(), diarization);
    let cleanup = match probe("speech.models.status") {
        Ok(_) => crate::doctor_cleanup::facts(client),
        Err(_) => Value::Null,
    };
    report.insert("cleanup".into(), cleanup);
    report.insert(
        "history".into(),
        probe("transcripts.stats").unwrap_or(Value::Null),
    );
    report.insert("osd".into(), crate::osd::doctor_facts(&client.socket));
    report.insert("app".into(), crate::app::doctor_facts(&client.socket));
    let home = crate::setup::config_home(|k| std::env::var_os(k));
    report.insert("omarchy".into(), crate::omarchy_check::check(&home));
    report.insert(
        "backend_probe".into(),
        backend_probe_facts(daemon_probe_cache.as_deref()),
    );
    report.insert(
        "environment".into(),
        json!({
            "DETTIVO_CONFIG": std::env::var_os("DETTIVO_CONFIG").is_some(),
            "DETTIVO_IPC_SOCKET": std::env::var_os("DETTIVO_IPC_SOCKET").is_some(),
            "DETTIVO_IPC_TOKEN": std::env::var_os("DETTIVO_IPC_TOKEN").is_some(),
            "DETTIVO_DATA_DIR": std::env::var_os("DETTIVO_DATA_DIR").is_some(),
            "DETTIVO_QA": std::env::var_os("DETTIVO_QA").is_some(),
            "DETTIVO_FORCE_CPU": std::env::var_os("DETTIVO_FORCE_CPU").is_some(),
        }),
    );
    let failed_probes = failed_probes.into_inner();
    if !failed_probes.is_empty() {
        healthy = false;
        report.get_mut("daemon").unwrap()["probes"] = Value::Object(failed_probes);
    }
    let report = Value::Object(report);
    if cli.json {
        output::result(cli, "doctor", &report);
    } else if !cli.quiet {
        print!("{}", crate::doctor_report::human(&report));
    }
    if healthy {
        Ok(())
    } else {
        Err(Failure::reported(
            Exit::Failure,
            "doctor found problems (see report)",
        ))
    }
}

/// `systemctl --user` facts about the two units; the unit blocks are
/// present with `unknown` values when systemd is absent, so the shape
/// holds on every machine.
fn service_facts() -> Value {
    let available = Command::new("systemctl")
        .args(["--user", "--version"])
        .output()
        .is_ok_and(|o| o.status.success());
    let probe = |unit: &str, verb: &str| -> String {
        if !available {
            return "unknown".to_string();
        }
        Command::new("systemctl")
            .args(["--user", verb, unit])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string())
    };
    json!({
        "systemd": available,
        "socket_unit": { "name": SOCKET_UNIT, "enabled": probe(SOCKET_UNIT, "is-enabled"), "active": probe(SOCKET_UNIT, "is-active") },
        "service_unit": { "name": "dettivod.service", "active": probe("dettivod.service", "is-active") },
    })
}

/// The compositor and session type from this process's environment, for
/// the machine rows when the daemon is unreachable (the daemon's own
/// detection answers otherwise).
pub fn session_facts(env: impl Fn(&str) -> Option<String>) -> Value {
    let session = match env("XDG_SESSION_TYPE").as_deref() {
        Some("x11") => "x11",
        Some("wayland") => "wayland",
        _ if env("WAYLAND_DISPLAY").is_some() => "wayland",
        _ if env("DISPLAY").is_some() => "x11",
        _ => "wayland",
    };
    let compositor = if env("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        Some("Hyprland".to_string())
    } else {
        env("XDG_CURRENT_DESKTOP")
            .filter(|s| !s.is_empty())
            .map(|s| s.split(':').next().unwrap_or(&s).to_string())
    };
    json!({ "compositor": compositor, "session": session })
}

/// Desktop portal interfaces and the two required for insertion and hotkeys.
pub fn portal_facts() -> Value {
    let output = Command::new("busctl")
        .args([
            "--user",
            "introspect",
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
        ])
        .output();
    let (available, interfaces, reason): (bool, Vec<String>, Option<String>) = match output {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            (true, portal_interfaces(&text), None)
        }
        Ok(o) => (
            false,
            Vec::new(),
            Some(
                String::from_utf8_lossy(&o.stderr)
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or("org.freedesktop.portal.Desktop does not answer")
                    .to_string(),
            ),
        ),
        Err(e) => (false, Vec::new(), Some(format!("busctl: {e}"))),
    };
    let has = |name: &str| interfaces.iter().any(|i| i == name);
    json!({
        "available": available,
        "reason": reason,
        "global_shortcuts": has("org.freedesktop.portal.GlobalShortcuts"),
        "remote_desktop": has("org.freedesktop.portal.RemoteDesktop"),
        "interfaces": interfaces,
    })
}

/// The portal interface names in `busctl introspect` output.
pub fn portal_interfaces(introspection: &str) -> Vec<String> {
    introspection
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|name| name.starts_with("org.freedesktop.portal."))
        .map(str::to_string)
        .collect()
}

/// The dictation gate's voice model, named here as a client sees no daemon crate.
const VAD_MODEL: (&str, &str) = ("whisper", "silero-vad");

/// Model readiness per provider, and the voice gate's model with its fetch command.
pub fn models_facts(status: &Value) -> Value {
    let rows = status["models"].as_array().cloned().unwrap_or_default();
    let count = |state: &str| rows.iter().filter(|r| r["readiness"] == state).count();
    let selected = rows
        .iter()
        .find(|r| r["is_selected"] == Value::Bool(true))
        .cloned()
        .unwrap_or(Value::Null);
    let mut providers: Vec<String> = rows
        .iter()
        .filter_map(|r| r["provider"].as_str().map(str::to_string))
        .collect();
    providers.sort();
    providers.dedup();
    let per_provider: Vec<Value> = providers
        .iter()
        .map(|p| {
            let mine: Vec<&Value> = rows.iter().filter(|r| r["provider"] == *p).collect();
            let of = |state: &str| mine.iter().filter(|r| r["readiness"] == state).count();
            json!({
                "provider": p,
                "total": mine.len(),
                "ready": of("ready"),
                "quarantined": of("quarantined"),
                "selected": mine.iter().find(|r| r["is_selected"] == Value::Bool(true)).map(|r| r["id"].clone()),
            })
        })
        .collect();
    let vad = rows
        .iter()
        .find(|r| r["provider"] == VAD_MODEL.0 && r["id"] == VAD_MODEL.1)
        .map_or_else(|| json!("missing"), |r| r["readiness"].clone());
    json!({
        "dir": status["models_dir"],
        "catalogue_version": status["catalogue_version"],
        "selected": selected,
        "quarantined": count("quarantined"),
        "ready": count("ready"),
        "providers": per_provider,
        "vad": {
            "model": format!("{}/{}", VAD_MODEL.0, VAD_MODEL.1),
            "readiness": vad,
            "action": matches!(vad.as_str(), Some("missing" | "partial" | "quarantined"))
                .then(|| format!("dettivo speech download --model {}", VAD_MODEL.1)),
        },
    })
}

/// Language model selection, provider order and engine readiness.
pub fn llm_facts(providers: &Value, engine: Value, models: &Value) -> Value {
    let rows = providers["providers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let local = rows
        .iter()
        .find(|p| p["id"] == "local")
        .cloned()
        .unwrap_or(Value::Null);
    let order: Vec<Value> = rows
        .iter()
        .map(|p| json!({ "id": p["id"], "available": p["available"], "model": p["model"] }))
        .collect();
    let selected = models["models"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|m| m["is_selected"] == Value::Bool(true))
                .cloned()
        })
        .unwrap_or(Value::Null);
    // The sideloaded fine-tune's row (ADR 0032) while a manifest
    // is in force, so one that does not resolve is named here.
    let experiment = models["models"]
        .as_array()
        .and_then(|rows| rows.iter().find(|m| m["source"] == "sideload").cloned())
        .unwrap_or(Value::Null);
    json!({
        "selected_provider": providers["selected"],
        "provider_order": order,
        "local_available": local["available"],
        "local_detail": local["detail"],
        "local_hint": local["hint"],
        "model": selected["id"],
        "model_readiness": selected["readiness"],
        "experiment": experiment,
        "engine": engine,
    })
}

/// Cached integrated-GPU vs CPU auto-backend probe verdicts from the
/// daemon's resolved `backend-probe.json` (or this process's XDG cache dir
/// when the daemon is unreachable). Only schema v1 entries are shown.
fn backend_probe_facts(daemon_path: Option<&str>) -> Value {
    let path = daemon_path
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            crate::paths::cache_dir(|k| std::env::var_os(k)).join("backend-probe.json")
        });
    let entries = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(|v| v["schema_version"].as_u64() == Some(1))
        .and_then(|v| v["entries"].as_array().cloned())
        .unwrap_or_default();
    let summaries: Vec<Value> = entries
        .into_iter()
        .map(|e| {
            let model_id = e["key"]["model_identity"]
                .as_str()
                .map(|raw| {
                    let path_part = raw.split(':').next().unwrap_or(raw);
                    std::path::Path::new(path_part)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(path_part)
                        .to_string()
                })
                .unwrap_or_default();
            json!({
                "engine": e["key"]["engine"],
                "model": model_id,
                "winner": e["winner"],
                "device_name": e["device_name"],
                "cpu_ms": e["cpu_ms"],
                "vulkan_ms": e["vulkan_ms"],
                "probed_unix": e["probed_unix"],
            })
        })
        .collect();
    json!({
        "cache_path": path.to_string_lossy(),
        "entries": summaries,
    })
}

/// The MCP surface: the server this CLI carries and the tools it would
/// offer against these capabilities.
fn mcp_facts(caps: &Value) -> Value {
    let shown = dettivo_mcp::tools::available(Some(caps));
    json!({
        "server": { "name": dettivo_mcp::SERVER_NAME, "version": dettivo_mcp::SERVER_VERSION },
        "tools": shown.len(),
        "resource_templates": dettivo_mcp::resources::templates().len(),
    })
}

#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
