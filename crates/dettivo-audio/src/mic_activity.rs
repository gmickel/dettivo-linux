//! External microphone capture stream classification and liveness filtering
//! for PipeWire nodes and links.

use std::collections::BTreeMap;

use crate::graph::Node;

/// One external application currently capturing from a microphone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveMicApp {
    /// Process id from `application.process.id`, when PipeWire reported it.
    pub pid: Option<u32>,
    /// Human-facing name (`application.name`, falling back to binary or node name).
    pub app_name: String,
    /// Executable name (`application.process.binary`), empty when absent.
    pub binary: String,
    /// PipeWire `node.name`.
    pub node_name: String,
}

/// Tracked state of a qualifying `Stream/Input/Audio` node in the PipeWire graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicStream {
    /// Extracted external application identity.
    pub app: ActiveMicApp,
    /// True only while PipeWire reports `NodeState::Running`.
    pub running: bool,
}

fn is_dettivo_token(s: &str) -> bool {
    s.trim().to_ascii_lowercase().starts_with("dettivo")
}

/// Classifies one PipeWire node's properties as an external microphone
/// capture stream candidate, excluding explicit sink/monitor captures and
/// Dettivo's own capture streams.
pub(crate) fn classify_input_stream(
    class: &str,
    node_name: &str,
    app_name: Option<&str>,
    binary: Option<&str>,
    pid: Option<&str>,
    capture_sink: Option<&str>,
    self_pid: u32,
) -> Option<ActiveMicApp> {
    if class != "Stream/Input/Audio" {
        return None;
    }
    if capture_sink.is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1") {
        return None;
    }
    let parsed_pid = pid.and_then(|p| p.trim().parse::<u32>().ok());
    if parsed_pid == Some(self_pid) {
        return None;
    }
    let binary = binary.unwrap_or("").trim().to_string();
    let app_name = app_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| (!binary.is_empty()).then_some(binary.as_str()))
        .unwrap_or(node_name)
        .trim()
        .to_string();
    if is_dettivo_token(node_name) || is_dettivo_token(&app_name) || is_dettivo_token(&binary) {
        return None;
    }
    if app_name.is_empty() && binary.is_empty() {
        return None;
    }
    Some(ActiveMicApp {
        pid: parsed_pid,
        app_name,
        binary,
        node_name: node_name.to_string(),
    })
}

/// Returns true when a PipeWire `Audio/Source` node is a monitor source
/// (captures desktop/sink output rather than a microphone).
pub(crate) fn is_monitor_source(
    node_name: &str,
    device_class: Option<&str>,
    media_role: Option<&str>,
    stream_monitor: Option<&str>,
) -> bool {
    node_name.trim().to_ascii_lowercase().ends_with(".monitor")
        || device_class.is_some_and(|v| v.trim().eq_ignore_ascii_case("monitor"))
        || media_role.is_some_and(|v| v.trim().eq_ignore_ascii_case("monitor"))
        || stream_monitor.is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// Returns external apps actively capturing from a microphone: the stream must
/// be `Running`, and at least one linked upstream node must be a non-monitor
/// `Audio/Source` (filtering out sink/monitor captures even when
/// `stream.capture.sink` was omitted).
pub(crate) fn active_apps(
    streams: &BTreeMap<u32, MicStream>,
    nodes: &BTreeMap<u32, Node>,
    links: &BTreeMap<u32, (u32, u32)>,
) -> Vec<ActiveMicApp> {
    streams
        .iter()
        .filter(|(_, s)| s.running)
        .filter(|(stream_id, _)| {
            let stream_id = **stream_id;
            let upstream: Vec<u32> = links
                .values()
                .filter_map(|&(out_node, in_node)| (in_node == stream_id).then_some(out_node))
                .collect();
            if upstream.is_empty() {
                // No PipeWire link into this stream yet: unlinked streams are
                // not capturing from a microphone.
                return false;
            }
            // Require at least one verified non-monitor Audio/Source upstream.
            upstream.iter().any(|id| {
                nodes
                    .get(id)
                    .is_some_and(|n| n.is_source && !n.is_sink && !n.is_monitor)
            })
        })
        .map(|(_, s)| s.app.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u32, is_source: bool, is_sink: bool, is_monitor: bool) -> Node {
        Node {
            id,
            name: format!("n{id}"),
            description: format!("n{id}"),
            is_source,
            is_sink,
            is_monitor,
        }
    }

    #[test]
    fn classify_input_stream_keeps_external_apps_and_drops_self_and_monitors() {
        let zoom = classify_input_stream(
            "Stream/Input/Audio",
            "ZOOM VoiceEngine",
            Some("ZOOM VoiceEngine"),
            Some("zoom"),
            Some("4242"),
            None,
            1000,
        )
        .expect("zoom mic stream");
        assert_eq!(zoom.pid, Some(4242));
        assert_eq!(zoom.binary, "zoom");
        assert_eq!(zoom.app_name, "ZOOM VoiceEngine");

        assert!(
            classify_input_stream(
                "Stream/Input/Audio",
                "dettivo-audio",
                Some("dettivo"),
                Some("dettivod"),
                Some("1000"),
                None,
                1000,
            )
            .is_none()
        );
        assert!(
            classify_input_stream(
                "Stream/Input/Audio",
                "dettivo-meeting",
                Some("Dettivo"),
                Some("dettivod"),
                Some("9999"),
                None,
                1000,
            )
            .is_none()
        );
        assert!(
            classify_input_stream(
                "Stream/Input/Audio",
                "OBS Desktop",
                Some("OBS"),
                Some("obs"),
                Some("5000"),
                Some("true"),
                1000,
            )
            .is_none()
        );
        assert!(
            classify_input_stream(
                "Audio/Source",
                "alsa_input.usb",
                Some("USB Mic"),
                None,
                None,
                None,
                1000,
            )
            .is_none()
        );
    }

    #[test]
    fn active_apps_requires_running_and_source_link_not_sink_monitor() {
        let mut nodes = BTreeMap::new();
        nodes.insert(1, node(1, true, false, false)); // microphone source
        nodes.insert(2, node(2, false, true, false)); // speaker sink (monitor)
        nodes.insert(3, node(3, true, false, true)); // Audio/Source monitor node

        let mk = |name: &str, running: bool| MicStream {
            app: ActiveMicApp {
                pid: Some(42),
                app_name: name.into(),
                binary: name.to_ascii_lowercase(),
                node_name: name.into(),
            },
            running,
        };
        let mut streams = BTreeMap::new();
        streams.insert(10, mk("Zoom", true)); // running + linked to mic
        streams.insert(11, mk("Slack", false)); // paused + linked to mic
        streams.insert(12, mk("Discord", true)); // running + unlinked
        streams.insert(13, mk("OBS", true)); // running + linked to sink monitor
        streams.insert(14, mk("Recorder", true)); // running + linked to Audio/Source monitor

        let mut links = BTreeMap::new();
        links.insert(100, (1, 10)); // mic -> Zoom
        links.insert(101, (1, 11)); // mic -> Slack (paused)
        links.insert(102, (2, 13)); // sink monitor -> OBS
        links.insert(103, (3, 14)); // Audio/Source monitor -> Recorder

        let active = active_apps(&streams, &nodes, &links);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].app_name, "Zoom");

        assert!(is_monitor_source(
            "alsa_output.pci.analog-stereo.monitor",
            None,
            None,
            None
        ));
        assert!(is_monitor_source(
            "virtual_src",
            Some("monitor"),
            None,
            None
        ));
        assert!(is_monitor_source(
            "virtual_src",
            None,
            Some("Monitor"),
            None
        ));
        assert!(is_monitor_source("virtual_src", None, None, Some("true")));
        assert!(!is_monitor_source(
            "alsa_input.usb-mic",
            Some("sound"),
            None,
            None
        ));
    }
}
