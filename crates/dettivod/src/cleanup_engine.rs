//! The daemon's cleanup tagger (ADR 0110): `[polish] cleanup_model`
//! resolved through the catalogue to its directory under
//! `<models>/cleanup/<id>/`, driven by `dettivo-engine-cleanup` over the
//! supervisor, and offered to the language crate as its `CleanupEngine`,
//! so every Polish pass (a dictation, `polish.test`, a transcription)
//! reaches the same process. A tag is refused, and Polish runs its rules,
//! while the model is not downloaded, fails its checksum, the binary is
//! not found or the engine is degraded.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dettivo_core::config::Loaded;
use dettivo_core::paths::Paths;
use dettivo_engine_proto::TagParams;
use dettivo_language::cleanup::{CleanupEngine, Hints, Rows, RuntimeConfig};
use dettivo_speech::cleanup::CleanupEngine as Driver;
use dettivo_speech::supervisor::Supervisor;

use crate::verify::Verifier;

/// The cleanup tagger bound to `[polish] cleanup_model`.
pub struct CleanupTagger {
    driver: Driver,
    model_id: String,
    dir: PathBuf,
    verifier: Verifier,
    /// `runtime_config.json`, read once the model verified.
    runtime: Mutex<Option<Arc<RuntimeConfig>>>,
    /// `[dictation] mode` is not `raw`, so a session start warms it.
    preload: bool,
}

impl CleanupTagger {
    /// The tagger `[polish] cleanup_model` names, or `None` when the key
    /// is empty or names no catalogue model.
    pub fn from_config(
        supervisor: Arc<Supervisor>,
        paths: &Paths,
        loaded: &Loaded,
        verifier: Verifier,
    ) -> Option<Self> {
        let id = loaded.config.polish.cleanup_model.trim();
        if id.is_empty() {
            return None;
        }
        let Some(dir) = crate::engines::model_path(paths, loaded, "cleanup", id) else {
            tracing::warn!(model = %id, "[polish] cleanup_model names no catalogue model; Polish runs its rules");
            return None;
        };
        Some(Self {
            driver: Driver::new(supervisor, dir.to_string_lossy().into_owned()),
            model_id: id.to_string(),
            dir,
            verifier,
            runtime: Mutex::new(None),
            preload: loaded.config.dictation.mode.trim() != "raw",
        })
    }

    /// Why a tag would not reach the model right now, without hashing.
    fn unavailable(&self) -> Option<String> {
        if !self.dir.is_dir() {
            return Some(format!(
                "cleanup/{} is not downloaded; run `{}`",
                self.model_id,
                crate::engines::download_command("cleanup", &self.model_id)
            ));
        }
        if let Err(why) = self.verifier.check(&self.dir) {
            return Some(why);
        }
        let status = self.driver.status();
        if status.path.is_none() {
            return Some(format!("{} not found", status.binary));
        }
        status.degraded.then(|| {
            format!(
                "{} is degraded after {} crashes",
                status.binary, status.crashes
            )
        })
    }

    /// Warms the engine for a dictation that starts now, on its own
    /// thread, when the dictation mode polishes and the model is ready.
    pub fn preload_session_start(self: &Arc<Self>) {
        if !self.preload || self.unavailable().is_some() {
            return;
        }
        let tagger = self.clone();
        let _ = std::thread::Builder::new()
            .name("cleanup-preload".into())
            .spawn(move || {
                if let Err(e) = tagger
                    .verifier
                    .ensure(&tagger.dir)
                    .and_then(|()| tagger.driver.preload().map_err(|e| e.to_string()))
                {
                    tracing::warn!(error = %e, "the cleanup tagger did not preload");
                }
            });
    }

    fn runtime(&self) -> Result<Arc<RuntimeConfig>, String> {
        let mut cached = self.runtime.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(cfg) = cached.as_ref() {
            return Ok(cfg.clone());
        }
        let path = self.dir.join("runtime_config.json");
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cfg = Arc::new(RuntimeConfig::parse(&text)?);
        *cached = Some(cfg.clone());
        Ok(cfg)
    }
}

impl CleanupEngine for CleanupTagger {
    fn model(&self) -> String {
        self.model_id.clone()
    }

    fn tag(
        &self,
        pieces: &[String],
        hints: &Hints,
        timeout: Duration,
    ) -> Result<(Rows, Arc<RuntimeConfig>), String> {
        if let Some(why) = self.unavailable() {
            return Err(why);
        }
        self.verifier.ensure(&self.dir)?;
        let runtime = self.runtime()?;
        let params = TagParams {
            pieces: pieces.to_vec(),
            asr: hints.asr.clone(),
            lang: hints.lang.clone(),
            style: hints.style.clone(),
        };
        let result = self.driver.tag(&params, timeout).map_err(|e| {
            tracing::warn!(error = %e, "the cleanup tagger failed; Polish runs its rules");
            e.to_string()
        })?;
        let rows = Rows::new(result.rows).ok_or("the cleanup tagger answered partial rows")?;
        Ok((rows, runtime))
    }
}
