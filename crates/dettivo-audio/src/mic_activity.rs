//! External microphone capture stream classification for PipeWire nodes.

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

fn is_dettivo_token(s: &str) -> bool {
    s.trim().to_ascii_lowercase().starts_with("dettivo")
}

/// Classifies one PipeWire node's properties as an external microphone
/// capture stream, excluding monitor/loopback captures and Dettivo's own
/// capture streams.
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

#[cfg(test)]
mod tests {
    use super::*;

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
            .is_none(),
            "self PID ignored"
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
            .is_none(),
            "dettivo stream name ignored even across PIDs"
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
            .is_none(),
            "monitor/sink capture ignored"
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
            .is_none(),
            "hardware source ignored"
        );
    }
}
