use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use dettivo_core::config::Loaded;
use dettivo_core::paths::Paths;
use dettivo_engine_proto::{Backend, RecognizeResult, Segment};
use dettivo_proto::methods::dictation::DictationMode;
use dettivo_proto::methods::transcripts::{TranscribeParams, TranscribeResult};
use dettivo_proto::methods::transfer::Direction;
use dettivo_speech::{Capabilities, EngineError, PreloadSource, RecognizeRequest, SttEngine};
use sha2::{Digest, Sha256};

use dettivo_core::qa::QaEnv;

use super::*;

struct MockEngine {
    text: String,
}

impl SttEngine for MockEngine {
    fn provider(&self) -> &str {
        "mock"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            supports_timestamps: true,
            supports_streaming: false,
            supported_languages: vec!["en".into()],
            max_duration_seconds: 3600,
            supports_custom_vocabulary: true,
            supports_model_deletion: false,
        }
    }
    fn preload(&self, _: PreloadSource) -> Result<(), EngineError> {
        Ok(())
    }
    fn recognize(&self, _: RecognizeRequest, _: Duration) -> Result<RecognizeResult, EngineError> {
        Ok(RecognizeResult {
            text: self.text.clone(),
            language: "en".into(),
            duration_ms: 1000,
            backend: Backend::Cpu,
            segments: vec![Segment {
                start_ms: 0,
                end_ms: 1000,
                text: self.text.clone(),
                words: Vec::new(),
            }],
        })
    }
    fn cancel(&self) {}
    fn backend(&self) -> Option<Backend> {
        None
    }
}

fn tone_wav_bytes() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..16_000 {
        let t = i as f32 / 16_000.0;
        let sample = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 12_000.0) as i16;
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    std::fs::read(&path).unwrap()
}

fn daemon_in_tmp() -> (tempfile::TempDir, Daemon, Loaded) {
    let tmp = tempfile::tempdir().unwrap();
    let paths = Paths::from_env(|key| match key {
        "HOME" | "XDG_RUNTIME_DIR" | "XDG_CONFIG_HOME" | "XDG_DATA_HOME" | "XDG_CACHE_HOME"
        | "XDG_STATE_HOME" => Some(tmp.path().into()),
        _ => None,
    });
    let daemon = Daemon::new(paths, &QaEnv::default()).unwrap();
    let loaded = daemon.config();
    (tmp, daemon, loaded)
}

fn upload_bytes(daemon: &Daemon, content_type: &str, bytes: &[u8]) -> String {
    let begun = daemon
        .transfers()
        .begin(Direction::Upload, content_type, bytes.len() as u64)
        .unwrap();
    let id = begun.transfer_id;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    daemon.transfers().chunk(&id, 1, &b64).unwrap();
    let sha = format!("{:x}", Sha256::digest(bytes));
    daemon.transfers().commit(&id, 1, &sha).unwrap();
    id
}

#[test]
fn transcribe_without_save_leaves_history_untouched_and_renders_all_formats() {
    let (_tmp, daemon, loaded) = daemon_in_tmp();
    let wav = tone_wav_bytes();
    let engine: Arc<dyn SttEngine> = Arc::new(MockEngine {
        text: "hello world from dettivo".into(),
    });

    for (fmt, expected_substr) in [
        ("txt", "Hello world from dettivo."),
        ("srt", "00:00:00,000 --> 00:00:01,000"),
        ("vtt", "WEBVTT\n\n00:00:00.000 --> 00:00:01.000"),
        ("json", ""),
    ] {
        let tid = upload_bytes(&daemon, "audio/wav", &wav);
        let params = TranscribeParams {
            transfer_id: tid,
            filename: "note.wav".into(),
            language: "en".into(),
            mode: DictationMode::DeterministicPolish,
            format: fmt.into(),
            provider: Some("mock".into()),
            model: Some("stub".into()),
            save: false,
        };
        let val = run_with_engine(
            &daemon,
            &params,
            &loaded,
            engine.clone(),
            "mock".into(),
            "stub".into(),
        )
        .unwrap();
        let res: TranscribeResult = serde_json::from_value(val).unwrap();
        assert!(
            res.reference.is_none(),
            "save=false must not create a History ref"
        );
        if fmt == "json" {
            assert!(res.rendered.is_none(), "json omits duplicate rendered");
            assert_eq!(res.segments.len(), 1);
            assert_eq!(res.mode, "deterministic_polish");
        } else {
            assert!(
                res.segments.is_empty(),
                "text/subtitle omits duplicate segments"
            );
            let rendered = res.rendered.as_deref().unwrap_or("");
            assert!(
                rendered.contains(expected_substr),
                "format {fmt}: rendered {:?} missing {:?}",
                rendered,
                expected_substr
            );
        }
    }

    let items = daemon
        .history()
        .with_store(|s| s.all(&dettivo_storage::dictations::ListFilter::default()))
        .unwrap();
    assert!(
        items.is_empty(),
        "ephemeral transcribe must not pollute History; found {} rows",
        items.len()
    );
}

#[test]
fn transcribe_with_save_persists_one_history_row() {
    let (_tmp, daemon, loaded) = daemon_in_tmp();
    let wav = tone_wav_bytes();
    let engine: Arc<dyn SttEngine> = Arc::new(MockEngine {
        text: "saved transcript check".into(),
    });
    let tid = upload_bytes(&daemon, "audio/wav", &wav);
    let params = TranscribeParams {
        transfer_id: tid,
        filename: "recording.wav".into(),
        language: "en".into(),
        mode: DictationMode::Raw,
        format: "txt".into(),
        provider: Some("mock".into()),
        model: Some("stub".into()),
        save: true,
    };
    let val = run_with_engine(
        &daemon,
        &params,
        &loaded,
        engine,
        "mock".into(),
        "stub".into(),
    )
    .unwrap();
    let res: TranscribeResult = serde_json::from_value(val).unwrap();
    let saved_ref = res.reference.expect("save=true must return a History ref");
    let items = daemon
        .history()
        .with_store(|s| s.all(&dettivo_storage::dictations::ListFilter::default()))
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, saved_ref.id.as_str());
    assert_eq!(items[0].final_text, "Saved transcript check");
    assert_eq!(items[0].raw_text, "saved transcript check");

    // Completed --save rows must not remain marked busy; delete succeeds immediately.
    daemon.history().delete(saved_ref.id.as_str()).unwrap();
    let after = daemon
        .history()
        .with_store(|s| s.all(&dettivo_storage::dictations::ListFilter::default()))
        .unwrap();
    assert!(after.is_empty());

    // A second consumer claiming the same transfer_id must fail cleanly.
    let err = daemon
        .transfers()
        .claim_upload(&params.transfer_id)
        .unwrap_err();
    assert_eq!(err.code, AppCode::NotFound.rpc_code());
}

#[test]
fn transcribe_decodes_opus_and_video_without_mutating_history() {
    let has_ffmpeg = std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !has_ffmpeg {
        return;
    }
    let (_tmp, daemon, loaded) = daemon_in_tmp();
    let media_dir = tempfile::tempdir().unwrap();
    let wav_path = media_dir.path().join("src.wav");
    std::fs::write(&wav_path, tone_wav_bytes()).unwrap();
    let engine: Arc<dyn SttEngine> = Arc::new(MockEngine {
        text: "video soundtrack decoded".into(),
    });

    for (name, content_type, args) in [
        (
            "memo.opus",
            "audio/opus",
            vec!["-c:a", "libopus", "-f", "ogg"],
        ),
        (
            "clip.mp4",
            "video/mp4",
            vec![
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=1",
                "-map",
                "1:v:0",
                "-map",
                "0:a:0",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-shortest",
            ],
        ),
    ] {
        let out = media_dir.path().join(name);
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-i"])
            .arg(&wav_path)
            .args(&args)
            .arg(&out)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg failed creating {name}");
        let bytes = std::fs::read(&out).unwrap();
        let tid = upload_bytes(&daemon, content_type, &bytes);
        let params = TranscribeParams {
            transfer_id: tid,
            filename: name.into(),
            language: "en".into(),
            mode: DictationMode::Raw,
            format: "txt".into(),
            provider: Some("mock".into()),
            model: Some("stub".into()),
            save: false,
        };
        let val = run_with_engine(
            &daemon,
            &params,
            &loaded,
            engine.clone(),
            "mock".into(),
            "stub".into(),
        )
        .unwrap();
        let res: TranscribeResult = serde_json::from_value(val).unwrap();
        assert_eq!(res.rendered.as_deref(), Some("Video soundtrack decoded\n"));
        assert!(res.reference.is_none());
    }
    let items = daemon
        .history()
        .with_store(|s| s.all(&dettivo_storage::dictations::ListFilter::default()))
        .unwrap();
    assert!(items.is_empty());
}

#[test]
fn apply_mode_keeps_multi_segment_text_consistent_and_reports_enhanced_fallback() {
    let (_tmp, _daemon, loaded) = daemon_in_tmp();
    let rules = RulesConfig::from_config(&loaded.config.polish);
    let llm = dettivo_core::config::polish_schema::Llm {
        provider: dettivo_core::config::llm_schema::LlmProviderChoice::OpenaiCompatible,
        endpoint_url: String::new(),
        ..dettivo_core::config::polish_schema::Llm::default()
    };
    let settings = Settings {
        replacements: &[],
        spoken_punctuation: true,
        protect_tokens: true,
        vocabulary: &[],
        rules: &rules,
        llm: &llm,
        local: None,
        cleanup: None,
    };
    let mut segs = vec![
        dettivo_proto::methods::meetings::Segment {
            index: 0,
            start_ms: 0,
            end_ms: 1000,
            text: "um first cue".into(),
            polished_text: None,
            speaker: None,
            speaker_id: None,
            speaker_confidence: None,
            source_type: dettivo_proto::methods::meetings::SegmentSource::Microphone,
            gap_before_ms: None,
            words: Vec::new(),
        },
        dettivo_proto::methods::meetings::Segment {
            index: 1,
            start_ms: 1000,
            end_ms: 2000,
            text: "uh second cue".into(),
            polished_text: None,
            speaker: None,
            speaker_id: None,
            speaker_confidence: None,
            source_type: dettivo_proto::methods::meetings::SegmentSource::Microphone,
            gap_before_ms: None,
            words: Vec::new(),
        },
    ];
    let (final_text, effective_mode, notice, _hash) = apply_mode(
        Mode::Enhanced,
        "um first cue uh second cue",
        &mut segs,
        &settings,
    );
    assert_eq!(effective_mode, "deterministic_polish");
    assert!(notice.is_some(), "provider fallback must surface a notice");
    let joined: Vec<&str> = segs
        .iter()
        .map(|s| s.polished_text.as_deref().unwrap())
        .collect();
    assert_eq!(final_text, joined.join(" "));
}
