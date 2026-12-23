//! The tagger: the model directory's three files (the INT8 ONNX model,
//! `tokenizer.json`, `runtime_config.json`), ONNX Runtime loaded from the
//! library beside the engine, and `tag`: each atom tokenized as the model
//! was trained (a space before every atom but the first), the batch run
//! in windows behind the `[BOS, asr, lang, style]` conditioning tokens,
//! and the five heads read at each atom's first token.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dettivo_engine_proto::host_cleanup::CleanupTagger;
use dettivo_engine_proto::{Backend, EngineError, LoadParams, LoadedResult, TagParams, TagResult};
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde::Deserialize;
use tokenizers::Tokenizer;

use crate::windows::{BODY, split};

/// The model file inside the directory.
pub const MODEL_FILE: &str = "cleanup_tagger.int8_compact.onnx";
/// The tokenizer.
pub const TOKENIZER_FILE: &str = "tokenizer.json";
/// The conditioning tokens and decoder weights.
pub const CONFIG_FILE: &str = "runtime_config.json";
/// Values per atom of each head, in the model's output order: action,
/// left and right punctuation projections, case, written form.
const WIDTHS: [usize; 5] = [15, 64, 64, 4, 11];
/// The unknown token, for an atom the tokenizer gives nothing for.
const UNK: u32 = 3;
/// The thread count a load without one gets, at most.
const MAX_DEFAULT_THREADS: usize = 4;

/// The conditioning tokens from `runtime_config.json`.
#[derive(Debug, Deserialize)]
struct Conditioning {
    bos_token_id: i64,
    eos_token_id: i64,
    asr_tokens: HashMap<String, i64>,
    lang_tokens: HashMap<String, i64>,
    style_tokens: HashMap<String, i64>,
}

impl Conditioning {
    fn token(table: &HashMap<String, i64>, key: &str, fallback: &str) -> Result<i64, EngineError> {
        table
            .get(key)
            .or_else(|| table.get(fallback))
            .copied()
            .ok_or_else(|| {
                EngineError::new("internal", format!("{CONFIG_FILE} has no {fallback} token"))
            })
    }

    fn prefix(&self, p: &TagParams) -> Result<[i64; 4], EngineError> {
        Ok([
            self.bos_token_id,
            Self::token(&self.asr_tokens, &p.asr, "unknown")?,
            Self::token(&self.lang_tokens, &p.lang, "auto")?,
            Self::token(&self.style_tokens, &p.style, "prose")?,
        ])
    }
}

/// A loaded tagger.
pub struct Tagger {
    session: Session,
    tokenizer: Tokenizer,
    conditioning: Conditioning,
    model: String,
    threads: usize,
}

/// The installed engines' directory, where the package puts the ONNX
/// Runtime library beside `dettivo-engine-diarize`.
const SYSTEM_ENGINE_DIR: &str = "/usr/lib/dettivo/engines";

/// Where `libonnxruntime.so` may be: beside the engine, under
/// `../lib/dettivo`, then in the installed engines' directory.
fn library_candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.push(dir.clone());
        dirs.push(dir.join("../lib/dettivo"));
    }
    dirs.push(PathBuf::from(SYSTEM_ENGINE_DIR));
    dirs.dedup();
    dirs.into_iter()
        .map(|d| d.join("libonnxruntime.so"))
        .collect()
}

/// Loads ONNX Runtime once per process. Only a success is kept: a load
/// that finds no library tries again, so installing it later serves the
/// next take without restarting the engine.
fn runtime() -> Result<(), EngineError> {
    static RUNTIME: Mutex<Option<PathBuf>> = Mutex::new(None);
    let mut loaded = RUNTIME.lock().unwrap_or_else(|p| p.into_inner());
    if loaded.is_some() {
        return Ok(());
    }
    let candidates = library_candidates();
    let path = candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| {
            let looked: Vec<String> = candidates.iter().map(|p| p.display().to_string()).collect();
            load_failed(format!(
                "libonnxruntime.so not found (looked in {})",
                looked.join(", ")
            ))
        })?;
    ort::init_from(&path)
        .map_err(|e| load_failed(format!("{}: {e}", path.display())))?
        .with_name("dettivo-engine-cleanup")
        .commit();
    tracing::info!(library = %path.display(), "ONNX Runtime loaded");
    *loaded = Some(path);
    Ok(())
}

fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, MAX_DEFAULT_THREADS)
}

fn load_failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::new("load_failed", e.to_string())
}

fn internal(e: impl std::fmt::Display) -> EngineError {
    EngineError::new("internal", e.to_string())
}

impl CleanupTagger for Tagger {
    fn load(params: &LoadParams) -> Result<Self, EngineError> {
        let dir = Path::new(&params.model);
        for file in [MODEL_FILE, TOKENIZER_FILE, CONFIG_FILE] {
            if !dir.join(file).is_file() {
                return Err(EngineError::new(
                    "model_missing",
                    format!("{} is missing", dir.join(file).display()),
                ));
            }
        }
        let config = std::fs::read_to_string(dir.join(CONFIG_FILE)).map_err(load_failed)?;
        let conditioning: Conditioning = serde_json::from_str(&config).map_err(load_failed)?;
        let tokenizer = Tokenizer::from_file(dir.join(TOKENIZER_FILE)).map_err(load_failed)?;
        runtime()?;
        let threads = params
            .threads
            .filter(|t| *t > 0)
            .map_or_else(default_threads, |t| t as usize);
        let session = Session::builder()
            .map_err(load_failed)?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(load_failed)?
            .with_intra_threads(threads)
            .map_err(load_failed)?
            .with_inter_threads(1)
            .map_err(load_failed)?
            .commit_from_file(dir.join(MODEL_FILE))
            .map_err(load_failed)?;
        if session.outputs().len() != WIDTHS.len() {
            return Err(load_failed(format!(
                "{MODEL_FILE} has {} outputs, not {}",
                session.outputs().len(),
                WIDTHS.len()
            )));
        }
        tracing::info!(model = %dir.display(), threads, "cleanup tagger loaded");
        Ok(Self {
            session,
            tokenizer,
            conditioning,
            model: params.model.clone(),
            threads,
        })
    }

    fn loaded(&self) -> LoadedResult {
        LoadedResult {
            model: self.model.clone(),
            backend: Backend::Cpu,
            reason: format!("ONNX Runtime on the CPU, {} threads", self.threads),
            fallback_reason: None,
            device_kind: Some(dettivo_engine_proto::DeviceKind::Cpu),
            device_name: None,
        }
    }

    fn tag(&mut self, params: &TagParams) -> Result<TagResult, EngineError> {
        let prefix = self.conditioning.prefix(params)?;
        let mut tokens = Vec::with_capacity(params.pieces.len());
        for (i, piece) in params.pieces.iter().enumerate() {
            let text = if i == 0 {
                piece.clone()
            } else {
                format!(" {piece}")
            };
            let ids = self
                .tokenizer
                .encode(text.as_str(), false)
                .map_err(internal)?;
            let ids = ids.get_ids();
            tokens.push(if ids.is_empty() {
                vec![UNK]
            } else {
                ids.to_vec()
            });
        }
        let lengths: Vec<usize> = tokens.iter().map(Vec::len).collect();
        let ends: Vec<bool> = params
            .pieces
            .iter()
            .map(|p| p.ends_with(['.', '!', '?']))
            .collect();
        let mut rows = Vec::with_capacity(params.pieces.len() * WIDTHS.iter().sum::<usize>());
        for window in split(&lengths, &ends, BODY) {
            let mut input: Vec<i64> = prefix.to_vec();
            let mut first = Vec::with_capacity(window.len());
            for atom in window {
                first.push(input.len());
                input.extend(tokens[atom].iter().take(BODY).map(|&t| i64::from(t)));
            }
            input.push(self.conditioning.eos_token_id);
            self.run(input, &first, &mut rows)?;
        }
        Ok(TagResult { rows })
    }
}

impl Tagger {
    /// Runs one window and appends the rows at the `first` positions.
    fn run(
        &mut self,
        input: Vec<i64>,
        first: &[usize],
        rows: &mut Vec<f32>,
    ) -> Result<(), EngineError> {
        let len = input.len();
        let ids = Tensor::from_array(([1usize, len], input)).map_err(internal)?;
        let mask = Tensor::from_array(([1usize, len], vec![1i64; len])).map_err(internal)?;
        let outputs = self
            .session
            .run(ort::inputs!["input_ids" => ids, "attention_mask" => mask])
            .map_err(internal)?;
        let mut heads = Vec::with_capacity(WIDTHS.len());
        for (k, width) in WIDTHS.iter().enumerate() {
            let (_, data) = outputs[k].try_extract_tensor::<f32>().map_err(internal)?;
            if data.len() != len * width {
                return Err(internal(format!(
                    "output {k} holds {} values for {len} tokens of width {width}",
                    data.len()
                )));
            }
            heads.push(data);
        }
        for &pos in first {
            for (data, width) in heads.iter().zip(WIDTHS) {
                rows.extend_from_slice(&data[pos * width..(pos + 1) * width]);
            }
        }
        Ok(())
    }
}
