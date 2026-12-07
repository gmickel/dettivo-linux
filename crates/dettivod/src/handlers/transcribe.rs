//! `transcripts.transcribe` (Linux addition): decodes a committed audio or
//! video upload to 16 kHz mono WAV, runs the chunked transcription pipeline on
//! the daemon's warm speech engine, applies the requested text mode, renders
//! `txt | srt | vtt | json`, and leaves History untouched unless `save` is true.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use dettivo_audio::decode::{self, DecodeError};
use dettivo_language::cleanup::Cleanup;
use dettivo_language::pipeline::{self, Mode, Settings};
use dettivo_language::policy::RulesConfig;
use dettivo_proto::error::{AppCode, ErrorDetails, JsonRpcError};
use dettivo_proto::events::{JobProgressPayload, Topic};
use dettivo_proto::methods::dictation::DictationMode;
use dettivo_proto::methods::transcripts::{TranscribeParams, TranscribeResult};
use dettivo_storage::item::{DictationItem, ItemStatus, SourceKind};
use dettivo_storage::retention::{AUDIO_FILE, ArtifactPolicy};
use dettivo_transcribe::render::{OutputFormat, RenderInput};
use dettivo_transcribe::{JobError, Request, Stage, WavSource};
use serde_json::{Value, json};

use super::{json, params};

use crate::daemon::Daemon;
use crate::history::store_error;
use crate::jobs::{settings_of, transcript_ref};

#[cfg(test)]
#[path = "transcribe_tests.rs"]
mod tests;

fn invalid(message: impl Into<String>) -> JsonRpcError {
    JsonRpcError::new(AppCode::InvalidParams, message, ErrorDetails::empty())
}

/// Removes temporary files on drop unless disarmed.
struct CleanupGuard(Option<PathBuf>);

impl CleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn keep(&mut self) {
        self.0 = None;
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn publish_progress(
    daemon: &Daemon,
    job_id: &str,
    progress: f64,
    chunks: Option<(u32, u32)>,
    stage: Stage,
) {
    daemon.bus().publish(
        Topic::JobProgress,
        json!(JobProgressPayload {
            job_id: job_id.to_string(),
            progress,
            chunks_done: chunks.map(|c| c.0),
            chunks_total: chunks.map(|c| c.1),
            stage: Some(stage.as_str().to_string()),
        }),
    );
}

fn sanitize_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = base.chars().filter(|c| !c.is_control()).collect();
    if clean.is_empty() {
        "transcribe".to_string()
    } else {
        clean
    }
}

fn pipeline_mode(mode: DictationMode) -> Mode {
    match mode {
        DictationMode::Raw => Mode::Raw,
        DictationMode::DeterministicPolish | DictationMode::Polish => Mode::DeterministicPolish,
        DictationMode::Enhanced => Mode::Enhanced,
    }
}

/// `transcripts.transcribe`.
pub fn transcribe(daemon: &Daemon, params_value: Value) -> Result<Value, JsonRpcError> {
    let p: TranscribeParams = params(params_value)?;
    let loaded = daemon.config();
    let provider = p
        .provider
        .clone()
        .unwrap_or_else(|| loaded.config.speech.provider.clone());
    let model = p
        .model
        .clone()
        .unwrap_or_else(|| loaded.config.speech.model.clone());
    let (engine, _) = daemon
        .engines()
        .engine_for(&daemon.paths, &loaded, &provider, &model)?;
    run_with_engine(daemon, &p, &loaded, engine, provider, model)
}

pub(crate) fn run_with_engine(
    daemon: &Daemon,
    p: &TranscribeParams,
    loaded: &dettivo_core::config::Loaded,
    engine: std::sync::Arc<dyn dettivo_speech::SttEngine>,
    provider: String,
    model: String,
) -> Result<Value, JsonRpcError> {
    let format = OutputFormat::parse(&p.format).ok_or_else(|| {
        invalid(format!(
            "format {:?} is unknown; use txt, srt, vtt or json",
            p.format
        ))
    })?;
    let upload = daemon.transfers().claim_upload(&p.transfer_id)?;
    let source_path = upload.path.clone();
    let _source_guard = CleanupGuard::new(source_path.clone());
    let max_seconds = loaded.config.history.max_import_seconds;
    let info = decode::probe(&source_path, &upload.content_type).map_err(|e| {
        let code = match e {
            DecodeError::Io(_) | DecodeError::TooLong { .. } => AppCode::InternalError,
            _ => AppCode::InvalidParams,
        };
        JsonRpcError::new(code, e.to_string(), ErrorDetails::empty())
    })?;
    if info.duration_ms.is_some_and(|d| d > max_seconds * 1000) {
        return Err(invalid(DecodeError::TooLong { max_seconds }.to_string()));
    }

    let n = daemon.jobs().import_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let job_id = format!("job_transcribe_{n}");
    let wav_path = source_path.with_extension("transcribe.wav");
    let mut wav_guard = CleanupGuard::new(wav_path.clone());

    publish_progress(daemon, &job_id, 0.0, None, Stage::Decoding);
    let (decoded_info, samples) = decode::decode_to_wav(
        &source_path,
        &upload.content_type,
        &wav_path,
        Some(max_seconds),
    )
    .map_err(|e| {
        publish_progress(daemon, &job_id, 0.0, None, Stage::Failed);
        let code = match e {
            DecodeError::UnsupportedType(_)
            | DecodeError::NoContainer(_)
            | DecodeError::Mismatch { .. }
            | DecodeError::Codec(_)
            | DecodeError::TooLong { .. } => AppCode::InvalidParams,
            DecodeError::Io(_) | DecodeError::Decode(_) => AppCode::InternalError,
        };
        JsonRpcError::new(code, e.to_string(), ErrorDetails::empty())
    })?;
    let decoded_ms = samples * 1000 / 16_000;
    let start_offset_ms = decoded_info.start_offset_ms.max(info.start_offset_ms);

    let mut wav_source = WavSource::open(&wav_path).map_err(|e| {
        publish_progress(daemon, &job_id, 0.0, None, Stage::Failed);
        JsonRpcError::new(AppCode::InternalError, e, ErrorDetails::empty())
    })?;

    let d = &loaded.config.dictation;
    let language = if p.language.trim().is_empty() {
        if d.language.trim().is_empty() {
            "auto".to_string()
        } else {
            d.language.clone()
        }
    } else {
        p.language.trim().to_string()
    };
    let request = Request {
        language: language.clone(),
        prompt: dettivo_speech::vocabulary_prompt(&dettivo_core::config::vocabulary_schema::terms(
            &d.vocabulary,
        )),
        from_system: false,
    };
    let cancel = AtomicBool::new(false);
    let settings = settings_of(loaded);
    let transcript = dettivo_transcribe::run(
        &mut wav_source,
        engine.as_ref(),
        &request,
        &settings,
        &cancel,
        &mut |prog| {
            publish_progress(
                daemon,
                &job_id,
                prog.fraction(),
                Some((prog.chunks_done, prog.chunks_total)),
                prog.stage,
            );
        },
    )
    .map_err(|e| {
        publish_progress(daemon, &job_id, 0.0, None, Stage::Failed);
        let code = match e {
            JobError::NoTimestamps { .. } => AppCode::InvalidParams,
            _ => AppCode::InternalError,
        };
        JsonRpcError::new(code, e.to_string(), ErrorDetails::empty())
    })?;

    let replacements: Vec<(String, String)> = d
        .replacements
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let rules = RulesConfig::from_config(&loaded.config.polish);
    let local: std::sync::Arc<dyn dettivo_language::provider::LocalEngine> =
        daemon.engines().local_llm();
    let cleanup: Option<std::sync::Arc<dyn dettivo_language::cleanup::CleanupEngine>> =
        daemon.engines().cleanup().map(|c| c as _);
    let heard_language = match transcript.language.is_empty() {
        true => language.as_str(),
        false => transcript.language.as_str(),
    };
    let lang_settings = Settings {
        replacements: &replacements,
        spoken_punctuation: d.spoken_punctuation,
        protect_tokens: d.protect_tokens,
        vocabulary: &d.vocabulary,
        rules: &rules,
        llm: &loaded.config.llm,
        local: Some(&local),
        cleanup: cleanup.as_ref().map(|engine| Cleanup {
            engine,
            asr: &provider,
            language: heard_language,
        }),
    };
    let mode = pipeline_mode(p.mode);
    let mut segments = transcript.contract_segments();
    if start_offset_ms > 0 {
        for seg in &mut segments {
            seg.start_ms = seg.start_ms.saturating_add(start_offset_ms);
            seg.end_ms = seg.end_ms.saturating_add(start_offset_ms);
            for w in &mut seg.words {
                w.start_ms = w.start_ms.saturating_add(start_offset_ms);
                w.end_ms = w.end_ms.saturating_add(start_offset_ms);
            }
        }
    }
    let (final_text, effective_mode, polish_notice, policy_hash) =
        apply_mode(mode, &transcript.text, &mut segments, &lang_settings);
    let combined_notice = polish_notice
        .as_ref()
        .map(|n| format!("{}: {}", n.kind.as_str(), n.reason))
        .or_else(|| transcript.notice.clone());

    let final_language = if !transcript.language.is_empty() {
        transcript.language.clone()
    } else {
        language
    };
    let duration_ms = if transcript.duration_ms > 0 {
        transcript.duration_ms
    } else {
        decoded_ms
    };

    let reference = if p.save {
        let history = daemon.history();
        let filename = sanitize_filename(&p.filename);
        let mut item = DictationItem::new(SourceKind::AudioImport);
        item.status = ItemStatus::Completed;
        item.title = filename
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dettivo_storage::item::title_for(&final_text));
        item.mode = effective_mode.to_string();
        item.stt_provider = provider.clone();
        item.stt_model = model.clone();
        item.language = final_language.clone();
        item.duration_ms = duration_ms;
        item.raw_text = transcript.text.clone();
        item.final_text = final_text.clone();
        item.segments = segments.clone();
        item.policy_hash = policy_hash;
        item.notice = polish_notice
            .and_then(|n| serde_json::to_value(n).ok())
            .or_else(|| transcript.notice.clone().map(Value::String));
        let retention = history.retention();
        let keep_audio = retention.keep_audio && retention.artifacts != ArtifactPolicy::None;
        let mut retained_dest: Option<PathBuf> = None;
        if keep_audio {
            let dest = history.artifacts().dir(&item.id).join(AUDIO_FILE);
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::rename(&wav_path, &dest).is_ok() {
                wav_guard.keep();
                item.audio_path = Some(dest.to_string_lossy().into_owned());
                retained_dest = Some(dest);
            } else if std::fs::copy(&wav_path, &dest).is_ok() {
                item.audio_path = Some(dest.to_string_lossy().into_owned());
                retained_dest = Some(dest);
            }
        }
        if let Err(e) = history.save_completed_item(&item) {
            if let Some(dest) = retained_dest {
                let _ = std::fs::remove_file(&dest);
            }
            return Err(store_error(e));
        }
        Some(transcript_ref(&item.id)?)
    } else {
        None
    };

    publish_progress(daemon, &job_id, 1.0, None, Stage::Done);

    let (rendered, wire_segments) = if format == OutputFormat::Json {
        (None, segments)
    } else {
        let text = dettivo_transcribe::render::render(
            format,
            &RenderInput {
                text: &final_text,
                raw_text: &transcript.text,
                language: &final_language,
                mode: effective_mode,
                provider: &provider,
                model: &model,
                duration_ms,
                segments: &segments,
                notice: combined_notice.as_deref(),
                reference: reference.as_ref(),
            },
        );
        (Some(text), Vec::new())
    };

    json(TranscribeResult {
        text: final_text,
        raw_text: transcript.text,
        rendered,
        format: format.as_str().to_string(),
        language: final_language,
        mode: effective_mode.to_string(),
        provider,
        model,
        duration_ms,
        segments: wire_segments,
        notice: combined_notice,
        reference,
        job_id,
    })
}

fn apply_mode(
    mode: Mode,
    raw_text: &str,
    segments: &mut [dettivo_proto::methods::meetings::Segment],
    settings: &Settings<'_>,
) -> (
    String,
    &'static str,
    Option<dettivo_language::enhanced::Notice>,
    Option<String>,
) {
    if segments.len() <= 1 {
        let out = pipeline::run(mode, raw_text, None, settings);
        if let Some(seg) = segments.first_mut() {
            if mode != Mode::Raw || out.text != seg.text {
                seg.polished_text = Some(out.text.clone());
            }
        }
        let eff = if mode == Mode::Enhanced && out.enhanced.is_none() && out.notice.is_some() {
            "deterministic_polish"
        } else {
            mode.as_str()
        };
        return (out.text, eff, out.notice, Some(out.policy_hash));
    }
    let mut joined = Vec::with_capacity(segments.len());
    let mut first_notice = None;
    let mut policy_hash = None;
    let mut any_enhanced = false;
    for seg in segments.iter_mut() {
        let out = pipeline::run(mode, &seg.text, None, settings);
        if policy_hash.is_none() {
            policy_hash = Some(out.policy_hash);
        }
        if first_notice.is_none() {
            first_notice = out.notice;
        }
        if out.enhanced.is_some() {
            any_enhanced = true;
        }
        if mode != Mode::Raw || out.text != seg.text {
            seg.polished_text = Some(out.text.clone());
        }
        let trimmed = out.text.trim();
        if !trimmed.is_empty() {
            joined.push(trimmed.to_string());
        }
    }
    let eff = if mode == Mode::Enhanced && !any_enhanced && first_notice.is_some() {
        "deterministic_polish"
    } else {
        mode.as_str()
    };
    (joined.join(" "), eff, first_notice, policy_hash)
}
