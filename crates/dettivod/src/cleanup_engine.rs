//! The daemon's cleanup tagger (ADR 0110): `[polish] cleanup_model`
//! resolved through the catalogue to its directory under
//! `<models>/cleanup/<id>/`, driven by `dettivo-engine-cleanup` over the
//! supervisor, and offered to the language crate as its `CleanupEngine`,
//! so every Polish pass (a dictation, `polish.test`, a transcription)
//! reaches the same process. A tag is refused, and Polish runs its rules,
//! while the model is not downloaded or fails its checksum, the binary is
//! not found, or the engine does not answer within the caller's deadline;
//! that deadline covers the readiness checks, the checksum, the wait for
//! the engine and its load as well as the tag, and an answer after it is
//! dropped.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use dettivo_core::config::Loaded;
use dettivo_core::paths::Paths;
use dettivo_engine_proto::TagParams;
use dettivo_language::cleanup::{CleanupEngine, Hints, Rows, RuntimeConfig};
use dettivo_speech::cleanup::CleanupEngine as Driver;
use dettivo_speech::supervisor::Supervisor;

use crate::verify::Verifier;

/// `runtime_config.json`, read once the model verified.
type RuntimeCache = Mutex<Option<Arc<RuntimeConfig>>>;

/// The most tags in flight at once. A tag whose take gave up keeps its
/// worker until the engine's slot frees; past this many, a new take runs
/// its rules at once instead of queueing behind them.
const MAX_IN_FLIGHT: usize = 2;

/// The cleanup tagger bound to `[polish] cleanup_model`.
pub struct CleanupTagger {
    shared: Arc<Shared>,
    /// `[dictation] mode` is not `raw`, so a session start warms it.
    preload: bool,
}

/// What a tag's worker thread needs, shared with the tagger.
struct Shared {
    driver: Driver,
    model_id: String,
    dir: PathBuf,
    verifier: Verifier,
    runtime: RuntimeCache,
    in_flight: AtomicUsize,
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
            shared: Arc::new(Shared {
                driver: Driver::new(supervisor, dir.to_string_lossy().into_owned()),
                model_id: id.to_string(),
                dir,
                verifier,
                runtime: Mutex::default(),
                in_flight: AtomicUsize::new(0),
            }),
            preload: loaded.config.dictation.mode.trim() != "raw",
        })
    }

    /// Warms the engine for a dictation that starts now, on its own
    /// thread, when the dictation mode polishes and the model is ready.
    pub fn preload_session_start(&self) {
        if !self.preload {
            return;
        }
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new()
            .name("cleanup-preload".into())
            .spawn(move || {
                if shared.unavailable().is_some() {
                    return;
                }
                if let Err(e) = shared
                    .verifier
                    .ensure_listed(&shared.dir)
                    .and_then(|()| shared.driver.preload().map_err(|e| e.to_string()))
                {
                    tracing::warn!(error = %e, "the cleanup tagger did not preload");
                }
            });
    }
}

impl Shared {
    /// Why a tag would not reach the model right now, without hashing. A
    /// degraded engine is left to the supervisor, whose backoff decides
    /// when the next attempt may start it.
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
        status
            .path
            .is_none()
            .then(|| format!("{} not found", status.binary))
    }

    /// Reads and caches the model's runtime config.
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

    /// One tag on the worker thread, every step under `deadline`.
    fn tag(
        &self,
        params: &TagParams,
        deadline: Instant,
    ) -> Result<(Rows, Arc<RuntimeConfig>), String> {
        if let Some(why) = self.unavailable() {
            return Err(why);
        }
        self.verifier.ensure_listed(&self.dir)?;
        let cfg = self.runtime()?;
        let result = self.driver.tag(params, deadline).map_err(|e| {
            tracing::warn!(error = %e, "the cleanup tagger failed; Polish runs its rules");
            e.to_string()
        })?;
        let rows = Rows::new(result.rows).ok_or("the cleanup tagger answered partial rows")?;
        Ok((rows, cfg))
    }
}

/// Holds one of the `MAX_IN_FLIGHT` places until the worker ends.
struct InFlight(Arc<Shared>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

impl CleanupEngine for CleanupTagger {
    fn model(&self) -> String {
        self.shared.model_id.clone()
    }

    fn tag(
        &self,
        pieces: &[String],
        hints: &Hints,
        timeout: Duration,
    ) -> Result<(Rows, Arc<RuntimeConfig>), String> {
        let deadline = Instant::now() + timeout;
        if self.shared.in_flight.fetch_add(1, Ordering::AcqRel) >= MAX_IN_FLIGHT {
            self.shared.in_flight.fetch_sub(1, Ordering::AcqRel);
            return Err("the cleanup tagger is still busy with earlier takes".into());
        }
        let place = InFlight(self.shared.clone());
        let params = TagParams {
            pieces: pieces.to_vec(),
            asr: hints.asr.clone(),
            lang: hints.lang.clone(),
            style: hints.style.clone(),
        };
        // The readiness checks, the checksum, the wait for the engine's
        // slot and its load run on their own thread, so none of them holds
        // the take past its deadline; a late answer finds the receiver gone
        // and is dropped, and the engine it loaded serves the next take.
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("cleanup-tag".into())
            .spawn(move || {
                let _ = tx.send(place.0.tag(&params, deadline));
                drop(place);
            })
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| {
                Err(format!(
                    "the cleanup tagger did not answer within {timeout:?}"
                ))
            })
    }
}
