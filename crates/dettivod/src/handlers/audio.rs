//! `audio.devices`: the capturable PipeWire nodes, the default source,
//! the pinned device (ADR 0006) and the always-ready microphone (ADR 0092).

use dettivo_audio::graph::State;
use dettivo_proto::error::{AppCode, ErrorDetails, JsonRpcError};
use dettivo_proto::methods::audio::{Device, DeviceKind, DevicesResult};
use serde_json::Value;

use crate::daemon::Daemon;

fn devices_from_state(snapshot: &State) -> Vec<Device> {
    let mut devices: Vec<Device> = snapshot
        .nodes
        .values()
        .map(|n| {
            let is_monitor = n.is_sink || n.is_monitor;
            Device {
                name: n.name.clone(),
                description: n.description.clone(),
                kind: if is_monitor {
                    DeviceKind::SinkMonitor
                } else {
                    DeviceKind::Source
                },
                is_default: !is_monitor
                    && snapshot.default_source.as_deref() == Some(n.name.as_str()),
            }
        })
        .collect();
    devices.sort_by(|a, b| a.name.cmp(&b.name));
    devices
}

/// `audio.devices`.
pub fn devices(daemon: &Daemon) -> Result<Value, JsonRpcError> {
    let pinned = daemon.config().config.audio.input_device.clone();
    let microphone_ready = daemon.dictation().ready().wire();
    let result = match daemon.audio() {
        None => DevicesResult {
            pipewire: false,
            default_source: None,
            default_sink: None,
            pinned,
            devices: Vec::new(),
            microphone_ready,
        },
        Some(service) => {
            let snapshot = service.snapshot();
            let devices = devices_from_state(&snapshot);
            DevicesResult {
                pipewire: service.connected(),
                default_source: snapshot.default_source,
                default_sink: snapshot.default_sink,
                pinned,
                devices,
                microphone_ready,
            }
        }
    };
    serde_json::to_value(result).map_err(|e| {
        JsonRpcError::new(
            AppCode::InternalError,
            format!("cannot encode result: {e}"),
            ErrorDetails::empty(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dettivo_audio::graph::Node;

    fn node(
        id: u32,
        name: &str,
        desc: &str,
        is_source: bool,
        is_sink: bool,
        is_monitor: bool,
    ) -> Node {
        Node {
            id,
            name: name.to_string(),
            description: desc.to_string(),
            is_source,
            is_sink,
            is_monitor,
        }
    }

    #[test]
    fn classifies_monitor_sources_and_sinks_as_sink_monitor() {
        let mut state = State {
            default_source: Some("usb-mic".to_string()),
            default_sink: Some("speakers".to_string()),
            ..State::default()
        };
        state
            .nodes
            .insert(1, node(1, "usb-mic", "USB Microphone", true, false, false));
        state.nodes.insert(
            2,
            node(2, "rnnoise-mic", "Noise Cancelling Mic", true, false, false),
        );
        state.nodes.insert(
            3,
            node(
                3,
                "speakers.monitor",
                "Monitor of Speakers",
                true,
                false,
                true,
            ),
        );
        state.nodes.insert(
            4,
            node(4, "speakers", "Built-in Speakers", false, true, false),
        );

        let devices = devices_from_state(&state);
        assert_eq!(devices.len(), 4);

        let by_name = |name: &str| devices.iter().find(|d| d.name == name).unwrap();
        assert_eq!(by_name("usb-mic").kind, DeviceKind::Source);
        assert!(by_name("usb-mic").is_default);

        assert_eq!(by_name("rnnoise-mic").kind, DeviceKind::Source);
        assert!(!by_name("rnnoise-mic").is_default);

        assert_eq!(by_name("speakers.monitor").kind, DeviceKind::SinkMonitor);
        assert!(!by_name("speakers.monitor").is_default);

        assert_eq!(by_name("speakers").kind, DeviceKind::SinkMonitor);
        assert!(!by_name("speakers").is_default);
    }

    #[test]
    fn monitor_node_is_never_marked_default_source() {
        let mut state = State {
            default_source: Some("speakers.monitor".to_string()),
            ..State::default()
        };
        state.nodes.insert(
            1,
            node(
                1,
                "speakers.monitor",
                "Monitor of Speakers",
                true,
                false,
                true,
            ),
        );

        let devices = devices_from_state(&state);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].kind, DeviceKind::SinkMonitor);
        assert!(!devices[0].is_default);
    }
}
