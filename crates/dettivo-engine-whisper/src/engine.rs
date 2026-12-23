//! whisper.cpp through `whisper-rs`: load a ggml model on the chosen
//! backend (Vulkan first, CPU on failure), recognize 16 kHz mono PCM with
//! optional VAD, a language and a vocabulary prompt, and return timestamped
//! segments. A load that names only a VAD model holds the Silero model
//! alone and answers `detect_speech` (`vad`). The protocol loop and the CLI
//! mode come from `dettivo-engine-proto`'s host.

use std::path::Path;

use dettivo_engine_proto::{
    Backend, BackendPreference, DetectSpeechParams, DetectSpeechResult, DeviceKind, EngineError,
    FeedSpeechParams, FeedSpeechResult, LoadParams, LoadedResult, RecognizeParams, RecognizeResult,
    Segment, SpeechEngine, backend,
};
use whisper_rs::{
    DtwMode, DtwParameters, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters,
    WhisperState,
};

use crate::check;
use crate::device;
use crate::vad::Vad;
use crate::words::{self, Spoken, Timing, dtw_safe_timestamps, tokens_of};

/// True when the binary was built with ggml's Vulkan backend.
pub const VULKAN_BUILT_IN: bool = cfg!(feature = "vulkan");

/// A loaded model.
pub struct Engine {
    /// `None` when the load named only a VAD model.
    context: Option<WhisperContext>,
    /// The Silero model of a VAD-only load.
    vad: Option<Vad>,
    /// The model path.
    pub model: String,
    /// The backend that loaded it.
    pub backend: Backend,
    /// Why that backend.
    pub reason: String,
    /// Hardware class of the chosen device.
    device_kind: DeviceKind,
    /// Device description reported by ggml, when on a GPU.
    device_name: Option<String>,
    vad_model: Option<String>,
    timing: Timing,
    /// The load's `threads`; `backend::speech_threads` decides when absent.
    threads: Option<u32>,
}

impl Engine {
    /// Loads `model` on the preferred backend, falling back to CPU when the
    /// GPU load fails, and says which happened.
    pub fn load_with(
        model: &str,
        preference: BackendPreference,
        force_cpu: bool,
        vad_model: Option<&str>,
    ) -> Result<Self, EngineError> {
        if let (true, Some(vad)) = (model.is_empty(), vad_model) {
            return Ok(Self {
                context: None,
                vad: Some(Vad::load(vad)?),
                model: String::new(),
                backend: Backend::Cpu,
                reason: "voice activity model only, on the CPU".into(),
                device_kind: DeviceKind::Cpu,
                device_name: None,
                vad_model: Some(vad.to_string()),
                timing: Timing::Plain,
                threads: None,
            });
        }
        if !Path::new(model).is_file() {
            return Err(EngineError::new(
                "model_missing",
                format!("model file not found: {model}"),
            ));
        }
        if let Some(vad) = vad_model {
            if !Path::new(vad).is_file() {
                return Err(EngineError::new(
                    "model_missing",
                    format!("VAD model file not found: {vad}"),
                ));
            }
        }
        let (mut first, mut why) =
            backend::choose_with_vulkan(preference, force_cpu, VULKAN_BUILT_IN, true).map_err(
                |why| EngineError::new("load_failed", backend::strict_vulkan_refused(&why)),
            )?;
        // An installed ICD is not a usable device: ggml has to enumerate
        // one, else whisper.cpp would open the model on the CPU while the
        // load was asked for and reported as Vulkan. Rank discrete ahead of
        // integrated so a dual-GPU machine never lands on its iGPU, and try
        // ranked devices in order before failing or falling back to CPU.
        let mut ranked_gpus = Vec::new();
        if first == Backend::Vulkan {
            ranked_gpus = device::ranked_gpus();
            if ranked_gpus.is_empty() {
                let none = "no Vulkan device enumerates in ggml".to_string();
                if preference == BackendPreference::Vulkan {
                    return Err(EngineError::new(
                        "load_failed",
                        backend::strict_vulkan_refused(&none),
                    ));
                }
                first = Backend::Cpu;
                why = none;
            }
        }
        let preset = words::dtw_preset(Path::new(model));
        let timing = if preset.is_some() {
            Timing::Dtw
        } else {
            Timing::Plain
        };
        let attempt = |gpu_index: Option<i32>| {
            let mut params = WhisperContextParameters::default();
            match gpu_index {
                Some(idx) => {
                    params.use_gpu(true);
                    params.gpu_device(idx);
                }
                None => {
                    params.use_gpu(false);
                }
            }
            if let Some(model_preset) = preset.clone() {
                params.dtw_parameters(DtwParameters {
                    mode: DtwMode::ModelPreset { model_preset },
                    ..DtwParameters::default()
                });
            }
            WhisperContext::new_with_params(model, params)
        };
        let (context, backend_used, reason, device_kind, device_name) = match first {
            Backend::Vulkan => {
                let n = ranked_gpus.len();
                let mut loaded = None;
                let mut last_err = String::new();
                for gpu in &ranked_gpus {
                    match attempt(Some(gpu.index)) {
                        Ok(ctx) => match ctx.create_state() {
                            Ok(_state) if device::last_state_used_gpu() => {
                                let msg = format!(
                                    "{why}; ggml enumerates {n} Vulkan device(s), selected {}",
                                    gpu.name
                                );
                                loaded = Some((
                                    ctx,
                                    Backend::Vulkan,
                                    msg,
                                    gpu.kind,
                                    Some(gpu.name.clone()),
                                ));
                                break;
                            }
                            Ok(_) => {
                                tracing::warn!(
                                    device = %gpu.name,
                                    "whisper.cpp silently fell back to CPU during state init"
                                );
                                last_err = format!(
                                    "Vulkan state initialization on {} fell back to CPU",
                                    gpu.name
                                );
                            }
                            Err(e) => {
                                tracing::warn!(
                                    device = %gpu.name,
                                    error = %e,
                                    "Vulkan state init failed on device"
                                );
                                last_err = e.to_string();
                            }
                        },
                        Err(e) => {
                            tracing::warn!(
                                device = %gpu.name,
                                error = %e,
                                "Vulkan load failed on device"
                            );
                            last_err = e.to_string();
                        }
                    }
                }
                match loaded {
                    Some(done) => done,
                    None if preference == BackendPreference::Vulkan => {
                        return Err(EngineError::new(
                            "load_failed",
                            backend::strict_vulkan_refused(&format!(
                                "Vulkan load failed: {last_err}"
                            )),
                        ));
                    }
                    None => {
                        tracing::warn!(error = %last_err, "all Vulkan devices failed, falling back to CPU");
                        let ctx = attempt(None).map_err(|e| {
                            EngineError::new(
                                "load_failed",
                                format!("CPU load failed after Vulkan failed: {e}"),
                            )
                        })?;
                        (
                            ctx,
                            Backend::Cpu,
                            format!("Vulkan load failed ({last_err}); CPU fallback"),
                            DeviceKind::Cpu,
                            None,
                        )
                    }
                }
            }
            Backend::Cpu => {
                let ctx = attempt(None)
                    .map_err(|e| EngineError::new("load_failed", format!("load failed: {e}")))?;
                (ctx, Backend::Cpu, why, DeviceKind::Cpu, None)
            }
            Backend::Cuda => {
                return Err(EngineError::new(
                    "load_failed",
                    "Whisper has no CUDA provider",
                ));
            }
        };
        tracing::info!(backend = ?backend_used, reason = %reason, timing = ?timing, "model loaded");
        Ok(Self {
            context: Some(context),
            vad: None,
            model: model.to_string(),
            backend: backend_used,
            reason,
            device_kind,
            device_name,
            vad_model: vad_model.map(str::to_string),
            timing,
            threads: None,
        })
    }

    /// One whisper.cpp pass over `audio` on `state`, primed with `prompt`:
    /// each segment with text, as whisper.cpp returned it, with its span
    /// and its text tokens.
    #[allow(clippy::too_many_arguments)]
    fn decode(
        &self,
        context: &WhisperContext,
        state: &mut WhisperState,
        backend: Backend,
        audio: &[f32],
        language: &str,
        prompt: Option<&str>,
        timed: bool,
    ) -> Result<(Vec<String>, Vec<Spoken>), EngineError> {
        let mut full = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        full.set_print_progress(false);
        full.set_print_special(false);
        full.set_print_realtime(false);
        full.set_print_timestamps(false);
        full.set_suppress_blank(true);
        full.set_n_threads(backend::speech_threads(self.threads, backend));
        full.set_language((language != "auto").then_some(language));
        if let Some(p) = prompt {
            full.set_initial_prompt(p);
        }
        if let Some(vad) = &self.vad_model {
            full.set_vad_model_path(Some(vad.as_str()));
        }
        full.set_token_timestamps(timed && self.timing == Timing::Plain);
        let mut token_beg = context.token_beg();
        if self.timing == Timing::Dtw {
            #[allow(unsafe_code)]
            // SAFETY: the callback reads the arguments whisper.cpp passes and
            // `token_beg`, which outlives `full` and the `state.full` call.
            unsafe {
                full.set_filter_logits_callback(Some(dtw_safe_timestamps));
                full.set_filter_logits_callback_user_data(
                    (&raw mut token_beg).cast::<std::os::raw::c_void>(),
                );
            }
        }
        state
            .full(full, audio)
            .map_err(|e| EngineError::new("internal", format!("inference: {e}")))?;
        let eot = context.token_eot();
        let (mut texts, mut spoken) = (Vec::new(), Vec::new());
        for i in 0..state.full_n_segments() {
            let Some(segment) = state.get_segment(i) else {
                continue;
            };
            let text = segment
                .to_str_lossy()
                .map(|s| s.into_owned())
                .unwrap_or_default();
            if text.trim().is_empty() {
                continue;
            }
            spoken.push(Spoken {
                span: (
                    segment.start_timestamp().max(0),
                    segment.end_timestamp().max(0),
                ),
                tokens: tokens_of(&segment, eot),
            });
            texts.push(text);
        }
        Ok((texts, spoken))
    }
}

impl SpeechEngine for Engine {
    fn load(params: &LoadParams, force_cpu: bool) -> Result<Self, EngineError> {
        let mut engine = Self::load_with(
            &params.model,
            params.backend_preference,
            force_cpu,
            params.vad_model.as_deref(),
        )?;
        engine.threads = params.threads;
        Ok(engine)
    }

    fn devices() -> Vec<dettivo_engine_proto::DeviceInfo> {
        if !VULKAN_BUILT_IN {
            return Vec::new();
        }
        device::ranked_gpus()
            .into_iter()
            .map(|g| dettivo_engine_proto::DeviceInfo {
                kind: g.kind,
                name: g.name,
                memory_total: g.memory_total,
            })
            .collect()
    }

    fn loaded(&self) -> LoadedResult {
        LoadedResult {
            model: self.model.clone(),
            backend: self.backend,
            reason: self.reason.clone(),
            fallback_reason: None,
            device_kind: Some(self.device_kind),
            device_name: self.device_name.clone(),
        }
    }

    fn recognize(
        &self,
        pcm: &[i16],
        params: &RecognizeParams,
        _progress: &mut dyn FnMut(f64),
    ) -> Result<RecognizeResult, EngineError> {
        let Some(context) = &self.context else {
            return Err(EngineError::new(
                "bad_request",
                "only a VAD model is loaded; load a Whisper model to recognize",
            ));
        };
        let language = params.language.as_str();
        let duration_ms = (pcm.len() as u64 * 1000) / 16_000;
        if pcm.is_empty() {
            return Ok(RecognizeResult {
                text: String::new(),
                language: language.to_string(),
                segments: Vec::new(),
                duration_ms: 0,
                backend: self.backend,
            });
        }
        let mut audio: Vec<f32> = vec![0.0; pcm.len()];
        whisper_rs::convert_integer_to_float_audio(pcm, &mut audio)
            .map_err(|e| EngineError::new("bad_request", format!("pcm conversion: {e}")))?;
        // whisper.cpp maps segment times back from VAD-compressed audio but
        // not token times, so words are timed only without VAD.
        let timed = params.timestamps && self.vad_model.is_none();
        let mut state = context
            .create_state()
            .map_err(|e| EngineError::new("internal", format!("state: {e}")))?;
        let actual_backend = if self.backend == Backend::Vulkan && !device::last_state_used_gpu() {
            tracing::warn!("whisper state initialized on CPU instead of Vulkan");
            Backend::Cpu
        } else {
            self.backend
        };
        let prompt = params.prompt.as_deref().filter(|p| !p.is_empty());
        let (texts, spoken) = self.decode(
            context,
            &mut state,
            actual_backend,
            &audio,
            language,
            prompt,
            timed,
        )?;
        // An English-only model (`*.en`) has no language detector worth
        // reading; everything else reports what whisper detected.
        let english_only = self.model.contains(".en.") || self.model.ends_with(".en");
        let detected = if language != "auto" {
            language.to_string()
        } else if english_only {
            "en".to_string()
        } else {
            whisper_rs::get_lang_str(state.full_lang_id_from_state())
                .map(str::to_string)
                .unwrap_or_else(|| "auto".into())
        };
        // A prompted take's listed terms are checked (ADR 0095).
        let revised = match (&params.vocabulary, prompt) {
            (Some(vocabulary), Some(_)) => check::run(&texts, &spoken, &vocabulary.terms, || {
                self.decode(
                    context,
                    &mut state,
                    actual_backend,
                    &audio,
                    &detected,
                    None,
                    false,
                )
                .map(|(texts, _)| texts)
            })?,
            _ => None,
        };
        let audio_cs = (pcm.len() / 160) as i64;
        let timed_segments = if timed {
            words::timed(&spoken, self.timing, audio_cs)
        } else {
            spoken.iter().map(|s| (s.span, Vec::new())).collect()
        };
        let mut text = String::new();
        let mut segments = Vec::new();
        for (i, ((start, end), words)) in timed_segments.into_iter().enumerate() {
            let piece = revised.as_ref().map_or(texts[i].trim(), |r| r[i].as_str());
            if piece.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(piece);
            // A segment the check rewrote has no tokens behind its words.
            let rewritten = piece != texts[i].trim();
            segments.push(Segment {
                start_ms: start as u64 * 10,
                end_ms: end as u64 * 10,
                text: piece.to_string(),
                words: if rewritten { Vec::new() } else { words },
            });
        }
        if !params.timestamps {
            segments.clear();
        }
        Ok(RecognizeResult {
            text,
            language: detected,
            segments,
            duration_ms,
            backend: actual_backend,
        })
    }

    fn detect_speech(
        &self,
        pcm: &[i16],
        params: &DetectSpeechParams,
    ) -> Result<DetectSpeechResult, EngineError> {
        self.vad
            .as_ref()
            .ok_or_else(|| {
                EngineError::new(
                    "bad_request",
                    "no voice activity model is loaded; load one with only vad_model",
                )
            })?
            .detect(pcm, params)
    }

    fn feed_speech(
        &self,
        pcm: &[i16],
        params: &FeedSpeechParams,
    ) -> Result<FeedSpeechResult, EngineError> {
        self.vad
            .as_ref()
            .ok_or_else(|| {
                EngineError::new(
                    "bad_request",
                    "no voice activity model is loaded; load one with only vad_model",
                )
            })?
            .feed(pcm, params)
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
