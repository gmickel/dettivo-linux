//! `dettivo audio`: list PipeWire microphones and sink monitors (`audio.devices`)
//! and pin or reset the dictation/meeting input device (`audio.input_device`).

use clap::Subcommand;
use serde_json::{Value, json};

use crate::Cli;
use crate::client::Client;
use crate::exit::Failure;
use crate::output;

/// `dettivo audio <what>`.
#[derive(Debug, Subcommand)]
pub enum AudioCmd {
    /// audio.devices: list microphones and sink monitors with default and pinned markers.
    Devices,
    /// config.set audio.input_device: pin a PipeWire microphone node name, or `default` to follow the system default.
    Set {
        /// PipeWire node name from `dettivo audio devices`, or `default` to follow the system default.
        device: String,
    },
}

/// Runs an `audio` subcommand.
pub fn run(cli: &Cli, client: &Client, what: &AudioCmd) -> Result<(), Failure> {
    match what {
        AudioCmd::Devices => {
            let result: Value = client.call("audio.devices", json!({}))?;
            output::result(cli, "audio.devices", &result);
            Ok(())
        }
        AudioCmd::Set { device } => {
            let value = normalize_device(device);
            let result: Value = client.call(
                "config.set",
                json!({ "key": "audio.input_device", "value": value }),
            )?;
            output::result(cli, "config.set", &result);
            Ok(())
        }
    }
}

/// Maps `default` (case-insensitive) to `""` so `config.set` clears a pinned device.
fn normalize_device(device: &str) -> &str {
    if device.eq_ignore_ascii_case("default") {
        ""
    } else {
        device
    }
}

/// Human-readable table for `audio.devices`, separating microphones from sink monitors.
pub fn render_devices(value: &Value) -> String {
    let pipewire = value
        .get("pipewire")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pinned = value
        .get("pinned")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let default_source = value.get("default_source").and_then(Value::as_str);
    let default_sink = value.get("default_sink").and_then(Value::as_str);

    if !pipewire {
        let mut out = String::from("PipeWire: unavailable\n");
        if !pinned.is_empty() {
            out.push_str(&format!("Pinned: {pinned}\n"));
        }
        return out;
    }

    let devices = value
        .get("devices")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut sources = Vec::new();
    let mut monitors = Vec::new();
    for dev in devices {
        match dev.get("kind").and_then(Value::as_str) {
            Some("sink_monitor") => monitors.push(dev),
            _ => sources.push(dev),
        }
    }

    let pinned_in_monitors = !pinned.is_empty()
        && monitors
            .iter()
            .any(|d| d.get("name").and_then(Value::as_str) == Some(pinned));

    let mut out = String::from("Microphones:\n");
    let mut pinned_seen = false;
    for dev in &sources {
        let name = dev.get("name").and_then(Value::as_str).unwrap_or("");
        let desc = dev
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let is_default = dev
            .get("is_default")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || default_source == Some(name);
        let is_pinned = !pinned.is_empty() && pinned == name;
        if is_pinned {
            pinned_seen = true;
        }
        let active = if pinned.is_empty() {
            is_default
        } else {
            is_pinned
        };
        let marker = if active { "*" } else { " " };
        let mut flags = Vec::new();
        if is_default {
            flags.push("default");
        }
        if is_pinned {
            flags.push("pinned");
        }
        out.push_str(&format_device_line(marker, desc, name, &flags));
    }

    if !pinned.is_empty() && !pinned_seen && !pinned_in_monitors {
        out.push_str(&format_device_line(
            "*",
            "",
            pinned,
            &["pinned", "disconnected"],
        ));
    } else if sources.is_empty() {
        out.push_str("  (none)\n");
    }

    if !monitors.is_empty() {
        out.push_str("Sink monitors:\n");
        for dev in &monitors {
            let name = dev.get("name").and_then(Value::as_str).unwrap_or("");
            let desc = dev
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let is_default_source = dev
                .get("is_default")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || default_source == Some(name);
            let is_pinned = !pinned.is_empty() && pinned == name;
            let active = if pinned.is_empty() {
                is_default_source
            } else {
                is_pinned
            };
            let marker = if active { "*" } else { " " };
            let mut flags = Vec::new();
            if default_sink == Some(name) || is_default_source {
                flags.push("default");
            }
            if is_pinned {
                flags.push("pinned");
            }
            out.push_str(&format_device_line(marker, desc, name, &flags));
        }
    }

    out
}

fn format_device_line(marker: &str, desc: &str, name: &str, flags: &[&str]) -> String {
    let label = if desc.is_empty() || desc == name {
        name.to_string()
    } else {
        format!("{desc}  ({name})")
    };
    if flags.is_empty() {
        format!("  {marker} {label}\n")
    } else {
        format!("  {marker} {label}  [{}]\n", flags.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_default_case_insensitively() {
        assert_eq!(normalize_device("default"), "");
        assert_eq!(normalize_device("DEFAULT"), "");
        assert_eq!(normalize_device("Default"), "");
        assert_eq!(normalize_device("alsa_input.usb"), "alsa_input.usb");
    }

    #[test]
    fn renders_sources_monitors_and_flags() {
        let payload = json!({
            "pipewire": true,
            "default_source": "alsa_input.desk",
            "default_sink": "alsa_output.speakers",
            "pinned": "",
            "devices": [
                {
                    "name": "alsa_input.desk",
                    "description": "Desk Mic",
                    "kind": "source",
                    "is_default": true
                },
                {
                    "name": "alsa_input.headset",
                    "description": "USB Headset",
                    "kind": "source",
                    "is_default": false
                },
                {
                    "name": "alsa_output.speakers",
                    "description": "Built-in Speakers",
                    "kind": "sink_monitor",
                    "is_default": false
                }
            ]
        });
        let rendered = render_devices(&payload);
        assert_eq!(
            rendered,
            concat!(
                "Microphones:\n",
                "  * Desk Mic  (alsa_input.desk)  [default]\n",
                "    USB Headset  (alsa_input.headset)\n",
                "Sink monitors:\n",
                "    Built-in Speakers  (alsa_output.speakers)  [default]\n",
            )
        );
    }

    #[test]
    fn marks_pinned_and_disconnected_devices() {
        let pinned_present = json!({
            "pipewire": true,
            "default_source": "alsa_input.desk",
            "default_sink": null,
            "pinned": "alsa_input.headset",
            "devices": [
                {
                    "name": "alsa_input.desk",
                    "description": "Desk Mic",
                    "kind": "source",
                    "is_default": true
                },
                {
                    "name": "alsa_input.headset",
                    "description": "USB Headset",
                    "kind": "source",
                    "is_default": false
                }
            ]
        });
        assert_eq!(
            render_devices(&pinned_present),
            concat!(
                "Microphones:\n",
                "    Desk Mic  (alsa_input.desk)  [default]\n",
                "  * USB Headset  (alsa_input.headset)  [pinned]\n",
            )
        );

        let pinned_missing = json!({
            "pipewire": true,
            "default_source": "alsa_input.desk",
            "default_sink": null,
            "pinned": "bluez_input.gone",
            "devices": [
                {
                    "name": "alsa_input.desk",
                    "description": "Desk Mic",
                    "kind": "source",
                    "is_default": true
                }
            ]
        });
        assert_eq!(
            render_devices(&pinned_missing),
            concat!(
                "Microphones:\n",
                "    Desk Mic  (alsa_input.desk)  [default]\n",
                "  * bluez_input.gone  [pinned, disconnected]\n",
            )
        );

        let pinned_monitor = json!({
            "pipewire": true,
            "default_source": "alsa_input.desk",
            "default_sink": "alsa_output.speakers",
            "pinned": "alsa_output.speakers",
            "devices": [
                {
                    "name": "alsa_input.desk",
                    "description": "Desk Mic",
                    "kind": "source",
                    "is_default": true
                },
                {
                    "name": "alsa_output.speakers",
                    "description": "Built-in Speakers",
                    "kind": "sink_monitor",
                    "is_default": false
                }
            ]
        });
        assert_eq!(
            render_devices(&pinned_monitor),
            concat!(
                "Microphones:\n",
                "    Desk Mic  (alsa_input.desk)  [default]\n",
                "Sink monitors:\n",
                "  * Built-in Speakers  (alsa_output.speakers)  [default, pinned]\n",
            )
        );

        let default_source_monitor = json!({
            "pipewire": true,
            "default_source": "speakers.monitor",
            "default_sink": "alsa_output.speakers",
            "pinned": "",
            "devices": [
                {
                    "name": "alsa_input.desk",
                    "description": "Desk Mic",
                    "kind": "source",
                    "is_default": false
                },
                {
                    "name": "speakers.monitor",
                    "description": "Monitor of Speakers",
                    "kind": "sink_monitor",
                    "is_default": true
                }
            ]
        });
        assert_eq!(
            render_devices(&default_source_monitor),
            concat!(
                "Microphones:\n",
                "    Desk Mic  (alsa_input.desk)\n",
                "Sink monitors:\n",
                "  * Monitor of Speakers  (speakers.monitor)  [default]\n",
            )
        );
    }

    #[test]
    fn renders_unavailable_pipewire_and_empty_devices() {
        let down = json!({
            "pipewire": false,
            "default_source": null,
            "default_sink": null,
            "pinned": "alsa_input.usb",
            "devices": []
        });
        assert_eq!(
            render_devices(&down),
            "PipeWire: unavailable\nPinned: alsa_input.usb\n"
        );

        let empty = json!({
            "pipewire": true,
            "default_source": null,
            "default_sink": null,
            "pinned": "",
            "devices": []
        });
        assert_eq!(render_devices(&empty), "Microphones:\n  (none)\n");
    }
}
