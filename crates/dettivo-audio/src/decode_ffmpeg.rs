//! Subprocess `ffmpeg` / `ffprobe` fallback for codecs and containers that
//! Symphonia does not decode in-process (Opus in Ogg/WebM/Matroska, or video
//! containers whose audio track uses a codec outside Symphonia's registry).
//!
//! Only invoked when in-process decoding cannot handle the codec or container;
//! container mismatches already detected by Symphonia never reach this fallback.

use std::path::Path;
use std::process::Command;

use crate::SAMPLE_RATE;
use crate::decode::{DecodeError, Info};

/// Checks whether `ffmpeg` is executable on `PATH`.
pub(crate) fn available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Probes `path` via `ffprobe` when Symphonia could not parse the container or
/// codec metadata directly; verifies `ffmpeg` is present to decode it.
pub(crate) fn probe(
    path: &Path,
    content_type: &str,
    expected_containers: &[&str],
    codec_hint: Option<&str>,
) -> Result<Info, DecodeError> {
    if !available() {
        let name = codec_hint.unwrap_or(content_type);
        return Err(DecodeError::Codec(format!(
            "no in-process decoder for {name}; install ffmpeg on PATH to decode Opus and video audio tracks"
        )));
    }
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "format=format_name,duration:stream=codec_name,sample_rate,channels,start_time",
            "-of",
            "json",
        ])
        .arg(path)
        .stdin(std::process::Stdio::null())
        .output();

    let Ok(out) = output else {
        // `ffprobe` is missing while `ffmpeg` is available: still verify the
        // container signature against `expected_containers` so a mismatched
        // upload is rejected before decode, and record the container that
        // actually matched so `decode_to_wav` pins the right demuxer.
        let Some(matched) = matched_container_magic(path, expected_containers)? else {
            return Err(DecodeError::Mismatch {
                declared: content_type.to_string(),
                detected: "unknown".into(),
            });
        };
        return Ok(Info {
            content_type: content_type.to_string(),
            container: matched.to_string(),
            codec: codec_hint.unwrap_or("unknown").to_string(),
            sample_rate: SAMPLE_RATE,
            channels: 1,
            duration_ms: None,
            start_offset_ms: 0,
        });
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let first = stderr.lines().next().unwrap_or("unreadable container");
        return Err(DecodeError::NoContainer(first.trim().to_string()));
    }

    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| DecodeError::NoContainer(format!("ffprobe output unreadable: {e}")))?;

    let format_names = parsed["format"]["format_name"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    if !format_matches(&format_names, expected_containers) {
        let detected = format_names
            .split(',')
            .next()
            .unwrap_or("unknown")
            .to_string();
        return Err(DecodeError::Mismatch {
            declared: content_type.to_string(),
            detected,
        });
    }

    let Some(stream) = parsed["streams"].as_array().and_then(|s| s.first()) else {
        return Err(DecodeError::Codec(
            "the container holds no audio track".into(),
        ));
    };
    let codec = stream["codec_name"]
        .as_str()
        .or(codec_hint)
        .unwrap_or("unknown")
        .to_string();
    let sample_rate = stream["sample_rate"]
        .as_str()
        .and_then(|s| s.parse::<u32>().ok())
        .or_else(|| stream["sample_rate"].as_u64().map(|v| v as u32))
        .unwrap_or(SAMPLE_RATE);
    let channels = stream["channels"]
        .as_u64()
        .map(|v| v.max(1) as u16)
        .unwrap_or(1);
    let duration_ms = parsed["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| (d * 1000.0).round() as u64);
    let start_offset_ms = stream["start_time"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|t| t.is_finite() && *t > 0.0)
        .map(|t| (t * 1000.0).round() as u64)
        .unwrap_or(0);
    let container = format_names
        .split(',')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("media")
        .to_string();

    Ok(Info {
        content_type: content_type.to_string(),
        container,
        codec,
        sample_rate,
        channels,
        duration_ms,
        start_offset_ms,
    })
}

/// Decodes the first audio track of `path` into a 16 kHz mono 16-bit WAV at
/// `out` using `ffmpeg`, enforcing `max_seconds` on the decoded length.
pub(crate) fn decode_to_wav(
    path: &Path,
    out: &Path,
    max_seconds: Option<u64>,
    info: Info,
) -> Result<(Info, u64), DecodeError> {
    if !available() {
        return Err(DecodeError::Codec(format!(
            "no in-process decoder for codec {}; install ffmpeg on PATH to decode Opus and video audio tracks",
            info.codec
        )));
    }
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-nostdin"]);
    if let Some(demuxer) = ffmpeg_demuxer(&info.container) {
        cmd.args(["-f", demuxer]);
    }
    cmd.arg("-i").arg(path).args([
        "-map",
        "0:a:0",
        "-vn",
        "-ac",
        "1",
        "-ar",
        &SAMPLE_RATE.to_string(),
        "-c:a",
        "pcm_s16le",
        "-f",
        "wav",
    ]);
    if let Some(secs) = max_seconds {
        // Decode one extra second so the sample-count check distinguishes
        // an audio file that is genuinely over the limit from one at the limit.
        cmd.args(["-t", &(secs.saturating_add(1)).to_string()]);
    }
    cmd.arg("-y").arg(out).stdin(std::process::Stdio::null());

    let result = cmd
        .output()
        .map_err(|e| DecodeError::Io(format!("cannot run ffmpeg: {e}")))?;
    if !result.status.success() {
        let _ = std::fs::remove_file(out);
        let stderr = String::from_utf8_lossy(&result.stderr);
        let first = stderr.lines().next().unwrap_or("ffmpeg exited non-zero");
        return Err(DecodeError::Decode(format!("ffmpeg: {}", first.trim())));
    }

    let reader = hound::WavReader::open(out)
        .map_err(|e| DecodeError::Decode(format!("decoded wav unreadable: {e}")))?;
    let written = u64::from(reader.duration());
    drop(reader);

    if let Some(secs) = max_seconds {
        if written > secs.saturating_mul(u64::from(SAMPLE_RATE)) {
            let _ = std::fs::remove_file(out);
            return Err(DecodeError::TooLong { max_seconds: secs });
        }
    }
    Ok((info, written))
}

fn format_matches(ffprobe_names: &str, expected: &[&str]) -> bool {
    let tokens: Vec<&str> = ffprobe_names.split(',').map(str::trim).collect();
    expected.iter().any(|want| match *want {
        "isomp4" => tokens
            .iter()
            .any(|t| matches!(*t, "mov" | "mp4" | "m4a" | "3gp" | "3g2" | "mj2")),
        "matroska" | "mkv" | "webm" => tokens.iter().any(|t| matches!(*t, "matroska" | "webm")),
        "ogg" => tokens.contains(&"ogg"),
        "wave" => tokens.contains(&"wav"),
        other => tokens.contains(&other),
    })
}

fn ffmpeg_demuxer(container: &str) -> Option<&'static str> {
    match container {
        "ogg" => Some("ogg"),
        "matroska" | "mkv" | "webm" => Some("matroska"),
        "isomp4" | "mov" | "mp4" | "m4a" => Some("mov"),
        "wave" | "wav" => Some("wav"),
        "flac" => Some("flac"),
        "caf" => Some("caf"),
        _ => None,
    }
}

fn matched_container_magic<'a>(
    path: &Path,
    expected: &[&'a str],
) -> Result<Option<&'a str>, DecodeError> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|e| DecodeError::Io(format!("{}: {e}", path.display())))?;
    let mut buf = [0u8; 16];
    let n = file
        .read(&mut buf)
        .map_err(|e| DecodeError::Io(format!("{}: {e}", path.display())))?;
    let head = &buf[..n];
    Ok(expected.iter().copied().find(|want| match *want {
        "ogg" => head.starts_with(b"OggS"),
        "matroska" | "mkv" | "webm" => head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]),
        "isomp4" => {
            head.len() >= 8
                && matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free")
        }
        "wave" => head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE",
        "flac" => head.starts_with(b"fLaC"),
        "caf" => head.starts_with(b"caff"),
        _ => false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matched_container_magic_returns_matroska_for_webm_opus() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.opus");
        std::fs::write(&path, [0x1a, 0x45, 0xdf, 0xa3, 0x9f, 0x42, 0x86, 0x81]).unwrap();
        let matched = matched_container_magic(&path, &["ogg", "matroska"]).unwrap();
        assert_eq!(matched, Some("matroska"));
        assert_eq!(ffmpeg_demuxer(matched.unwrap()), Some("matroska"));
    }
}
