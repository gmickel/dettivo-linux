//! Transcript renderers for standalone file transcription (`txt`, `srt`,
//! `vtt`, `json`), shared across CLI and daemon callers so formatting stays
//! identical on every platform.

use dettivo_proto::methods::meetings::Segment;
use dettivo_proto::runtime::TranscriptRef;
use serde_json::json;

/// Supported output formats for standalone transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// Plain transcript text.
    Txt,
    /// SubRip subtitle cues (`hh:mm:ss,mmm`).
    Srt,
    /// WebVTT subtitle cues (`hh:mm:ss.mmm`).
    Vtt,
    /// Structured JSON with text, segments, timing, and metadata.
    Json,
}

impl OutputFormat {
    /// All supported formats in display order.
    pub const ALL: [Self; 4] = [Self::Txt, Self::Srt, Self::Vtt, Self::Json];

    /// Parses a format name (`txt`, `srt`, `vtt`, `json`).
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "txt" | "text" => Some(Self::Txt),
            "srt" => Some(Self::Srt),
            "vtt" | "webvtt" => Some(Self::Vtt),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// Canonical wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }
}

/// Everything a renderer needs from a completed transcription run.
#[derive(Debug, Clone)]
pub struct RenderInput<'a> {
    /// Final text after the requested mode (`raw`, `polish`, `enhanced`).
    pub text: &'a str,
    /// Raw engine text before language processing.
    pub raw_text: &'a str,
    /// Detected or requested language tag.
    pub language: &'a str,
    /// Mode wire name (`raw`, `deterministic_polish`, `enhanced`).
    pub mode: &'a str,
    /// Speech provider id.
    pub provider: &'a str,
    /// Speech model id.
    pub model: &'a str,
    /// Decoded audio duration in milliseconds.
    pub duration_ms: u64,
    /// Timed segments from the chunked pipeline.
    pub segments: &'a [Segment],
    /// Optional notice (for example `"silent"`).
    pub notice: Option<&'a str>,
    /// Persisted History reference when `--save` was requested.
    pub reference: Option<&'a TranscriptRef>,
}

/// Formats `ms` as `hh:mm:ss,mmm` (SRT) or `hh:mm:ss.mmm` (VTT).
pub fn timestamp(ms: u64, separator: char) -> String {
    format!(
        "{:02}:{:02}:{:02}{separator}{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

/// Renders `input` in `format`.
pub fn render(format: OutputFormat, input: &RenderInput<'_>) -> String {
    match format {
        OutputFormat::Txt => render_txt(input.text),
        OutputFormat::Srt => render_srt(input.segments, input.text, input.duration_ms),
        OutputFormat::Vtt => render_vtt(input.segments, input.text, input.duration_ms),
        OutputFormat::Json => render_json(input),
    }
}

fn render_txt(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

fn cue_text(segment: &Segment) -> &str {
    segment
        .polished_text
        .as_deref()
        .unwrap_or(&segment.text)
        .trim()
}

/// Flattens embedded newlines/blank lines so a cue can never split or end early.
fn flatten_cue(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Escapes WebVTT markup characters and flattens whitespace so literal text stays literal.
fn escape_vtt(text: &str) -> String {
    flatten_cue(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn render_srt(segments: &[Segment], fallback_text: &str, duration_ms: u64) -> String {
    let mut out = String::new();
    let mut index = 1usize;
    for seg in segments {
        let body = flatten_cue(cue_text(seg));
        if body.is_empty() {
            continue;
        }
        let end_ms = seg.end_ms.max(seg.start_ms.saturating_add(1));
        if index > 1 {
            out.push('\n');
        }
        out.push_str(&format!(
            "{index}\n{} --> {}\n{body}\n",
            timestamp(seg.start_ms, ','),
            timestamp(end_ms, ',')
        ));
        index += 1;
    }
    if index == 1 {
        let trimmed = flatten_cue(fallback_text);
        if !trimmed.is_empty() {
            let end_ms = duration_ms.max(1000);
            out.push_str(&format!(
                "1\n{} --> {}\n{trimmed}\n",
                timestamp(0, ','),
                timestamp(end_ms, ',')
            ));
        }
    }
    out
}

fn render_vtt(segments: &[Segment], fallback_text: &str, duration_ms: u64) -> String {
    let mut out = String::from("WEBVTT\n");
    let mut wrote = false;
    for seg in segments {
        let body = escape_vtt(cue_text(seg));
        if body.is_empty() {
            continue;
        }
        let end_ms = seg.end_ms.max(seg.start_ms.saturating_add(1));
        out.push_str(&format!(
            "\n{} --> {}\n{body}\n",
            timestamp(seg.start_ms, '.'),
            timestamp(end_ms, '.')
        ));
        wrote = true;
    }
    if !wrote {
        let trimmed = escape_vtt(fallback_text);
        if !trimmed.is_empty() {
            let end_ms = duration_ms.max(1000);
            out.push_str(&format!(
                "\n{} --> {}\n{trimmed}\n",
                timestamp(0, '.'),
                timestamp(end_ms, '.')
            ));
        }
    }
    out
}

fn render_json(input: &RenderInput<'_>) -> String {
    let mut obj = json!({
        "text": input.text,
        "raw_text": input.raw_text,
        "language": input.language,
        "mode": input.mode,
        "provider": input.provider,
        "model": input.model,
        "duration_ms": input.duration_ms,
        "segments": input.segments,
    });
    if let Some(notice) = input.notice {
        obj["notice"] = json!(notice);
    }
    if let Some(reference) = input.reference {
        obj["ref"] = json!(reference);
    }
    let mut text = serde_json::to_string_pretty(&obj).unwrap_or_else(|_| obj.to_string());
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use dettivo_proto::methods::meetings::SegmentSource;

    fn seg(index: u32, start_ms: u64, end_ms: u64, text: &str) -> Segment {
        Segment {
            index,
            start_ms,
            end_ms,
            text: text.to_string(),
            speaker: None,
            speaker_id: None,
            speaker_confidence: None,
            source_type: SegmentSource::Microphone,
            words: Vec::new(),
            polished_text: None,
            gap_before_ms: None,
        }
    }

    fn sample<'a>(segments: &'a [Segment]) -> RenderInput<'a> {
        RenderInput {
            text: "Hello world. Second line.",
            raw_text: "hello world second line",
            language: "en",
            mode: "deterministic_polish",
            provider: "whisper",
            model: "base",
            duration_ms: 4250,
            segments,
            notice: None,
            reference: None,
        }
    }

    #[test]
    fn txt_renders_trimmed_line_and_handles_empty() {
        let segs = [seg(0, 0, 1000, "Hello world.")];
        assert_eq!(
            render(OutputFormat::Txt, &sample(&segs)),
            "Hello world. Second line.\n"
        );
        let mut empty = sample(&[]);
        empty.text = "   ";
        assert_eq!(render(OutputFormat::Txt, &empty), "");
    }

    #[test]
    fn srt_and_vtt_format_timed_cues_with_correct_separators() {
        let segs = [
            seg(0, 500, 2150, "Hello world."),
            seg(1, 2300, 4250, "Second line."),
        ];
        let srt = render(OutputFormat::Srt, &sample(&segs));
        assert_eq!(
            srt,
            "1\n00:00:00,500 --> 00:00:02,150\nHello world.\n\n2\n00:00:02,300 --> 00:00:04,250\nSecond line.\n"
        );
        let vtt = render(OutputFormat::Vtt, &sample(&segs));
        assert_eq!(
            vtt,
            "WEBVTT\n\n00:00:00.500 --> 00:00:02.150\nHello world.\n\n00:00:02.300 --> 00:00:04.250\nSecond line.\n"
        );
    }

    #[test]
    fn json_includes_segments_and_metadata() {
        let segs = [seg(0, 0, 1500, "Hello world.")];
        let raw = render(OutputFormat::Json, &sample(&segs));
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["text"], "Hello world. Second line.");
        assert_eq!(v["raw_text"], "hello world second line");
        assert_eq!(v["mode"], "deterministic_polish");
        assert_eq!(v["duration_ms"], 4250);
        assert_eq!(v["segments"].as_array().unwrap().len(), 1);
        assert!(v.get("ref").is_none());
    }

    #[test]
    fn vtt_escapes_markup_and_flattens_blank_lines() {
        let segs = [seg(0, 0, 1000, "Use <b>bold</b> & keep\n\nsingle cue.")];
        let vtt = render(OutputFormat::Vtt, &sample(&segs));
        assert!(vtt.contains("Use &lt;b&gt;bold&lt;/b&gt; &amp; keep single cue."));
        let srt = render(OutputFormat::Srt, &sample(&segs));
        assert!(srt.contains("Use <b>bold</b> & keep single cue."));
    }
}
