//! `transcripts.transcribe` (Linux addition, `docs/api/linux-deltas.md`):
//! transcribe a committed upload directly through the daemon's warm speech
//! engine and return the formatted transcript without mutating History unless
//! `save` is true.

use serde::{Deserialize, Serialize};

use crate::methods::dictation::DictationMode;
use crate::methods::meetings::Segment;
use crate::runtime::TranscriptRef;

fn default_mode() -> DictationMode {
    DictationMode::Raw
}

fn default_format() -> String {
    "txt".to_string()
}

/// `transcripts.transcribe` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscribeParams {
    /// Transfer id from a prior `transfer.begin` / `transfer.commit`.
    pub transfer_id: String,
    /// Original filename (sanitized for default titling when `save` is true).
    pub filename: String,
    /// BCP-47 language tag or `auto` (empty defaults to `[dictation] language`).
    #[serde(default)]
    pub language: String,
    /// Output text mode (`raw`, `deterministic_polish`/`polish`, or `enhanced`).
    #[serde(default = "default_mode")]
    pub mode: DictationMode,
    /// Output rendering format (`txt`, `srt`, `vtt`, `json`; default `txt`).
    #[serde(default = "default_format")]
    pub format: String,
    /// Speech provider override; absent means `[speech] provider`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Speech model override; absent means `[speech] model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Persist the result as a dictation History row when true (default false).
    #[serde(default)]
    pub save: bool,
}

/// `transcripts.transcribe` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscribeResult {
    /// Final transcript text after applying `mode`.
    pub text: String,
    /// Raw transcript text before language processing.
    pub raw_text: String,
    /// Formatted output for text/subtitle formats (`txt`, `srt`, `vtt`); omitted
    /// for `json` so structured segments are not duplicated on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered: Option<String>,
    /// Format used for rendering (`txt`, `srt`, `vtt`, `json`).
    pub format: String,
    /// Detected or requested language tag.
    pub language: String,
    /// Mode wire name (`raw`, `deterministic_polish`, `enhanced`).
    pub mode: String,
    /// Speech provider used.
    pub provider: String,
    /// Speech model used.
    pub model: String,
    /// Decoded audio duration in milliseconds.
    pub duration_ms: u64,
    /// Timed segments produced by the chunked pipeline (included for `json`;
    /// omitted for text/subtitle formats to keep responses compact).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<Segment>,
    /// Optional notice (for example `"silent"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// Persisted History reference, present only when `save` was true.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<TranscriptRef>,
    /// Job id emitted on `job.progress` events while transcribing.
    pub job_id: String,
}
