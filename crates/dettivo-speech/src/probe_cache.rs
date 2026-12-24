//! Persistent cache for the integrated-GPU vs CPU auto-backend probe.
//!
//! Stored under `$XDG_CACHE_HOME/dettivo/backend-probe.json` and keyed on
//! engine binary, engine binary identity, model identity, CPU model, GPU
//! device name, GPU PCI topology (plus `GGML_VK_VISIBLE_DEVICES`), and active
//! Vulkan ICD manifests plus referenced driver libraries so hardware, driver,
//! model, or engine updates invalidate automatically.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dettivo_engine_proto::Backend;
use serde::{Deserialize, Serialize};

use crate::engines::{LLM_BINARY, PARAKEET_BINARY, WHISPER_BINARY};

#[path = "probe_fingerprint.rs"]
mod fingerprint;
#[cfg(test)]
use fingerprint::driver_fingerprint_with;
use fingerprint::{cpu_model, driver_fingerprint_from_env, file_identity, gpu_topology};

/// Serializes in-process read-modify-write updates to the probe cache so
/// concurrent speech and LLM probes never drop each other's verdict.
static CACHE_LOCK: Mutex<()> = Mutex::new(());
/// Monotonic counter giving every atomic temp file a unique name within a PID.
static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

/// Filename under `$XDG_CACHE_HOME/dettivo/`.
pub const CACHE_FILE: &str = "backend-probe.json";

/// Schema version of the probe cache file.
pub const SCHEMA_VERSION: u32 = 1;

/// Vulkan must finish at or below this fraction of CPU wall time to beat the
/// CPU on an integrated GPU (otherwise CPU wins and skips Vulkan warm-up and
/// VRAM allocation).
pub const VULKAN_MARGIN: f64 = 0.85;

/// True when `binary` participates in automatic integrated-GPU probing.
pub fn is_probed_engine(binary: &str) -> bool {
    matches!(binary, WHISPER_BINARY | PARAKEET_BINARY | LLM_BINARY)
}

/// Cache key capturing every machine, driver, engine, and model input that can
/// change the Vulkan-vs-CPU speed ratio.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProbeKey {
    /// Engine binary name (`dettivo-engine-parakeet`, ...).
    pub engine: String,
    /// Package version plus engine binary size/mtime.
    pub engine_version: String,
    /// Canonical model path plus size/mtime.
    pub model_identity: String,
    /// Serving load profile for engines whose memory footprint depends on load
    /// parameters (LLM `context_length` and `lora` identity; empty for speech).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub load_profile: String,
    /// CPU model string from `/proc/cpuinfo`.
    pub cpu_model: String,
    /// Integrated GPU description reported by ggml (`device_name`).
    #[serde(default)]
    pub gpu_name: String,
    /// Sorted PCI display controller IDs plus `GGML_VK_VISIBLE_DEVICES`.
    pub gpu_topology: String,
    /// Active Vulkan ICD manifests and referenced driver `.so` sizes/mtimes
    /// in loader search order.
    pub driver_fingerprint: String,
}

/// One cached integrated-GPU vs CPU measurement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeEntry {
    /// Hardware, driver, engine, and model key.
    pub key: ProbeKey,
    /// Chosen backend (`cpu` or `vulkan`).
    pub winner: Backend,
    /// Integrated GPU description reported by ggml when probed.
    pub device_name: String,
    /// Measured CPU pass time in milliseconds.
    pub cpu_ms: f64,
    /// Measured warm Vulkan pass time in milliseconds.
    pub vulkan_ms: f64,
    /// Unix timestamp (seconds) when the measurement ran.
    pub probed_unix: u64,
}

/// On-disk JSON envelope for [`CACHE_FILE`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeCache {
    /// Schema version ([`SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Cached probe results.
    #[serde(default)]
    pub entries: Vec<ProbeEntry>,
}

impl Default for ProbeCache {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

impl ProbeCache {
    /// Reads the cache at `path`; a missing, unreadable, or stale-schema file
    /// returns an empty cache so probing never blocks startup.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(cache) if cache.schema_version == SCHEMA_VERSION => cache,
            Ok(_) | Err(_) => Self::default(),
        }
    }

    /// Writes the cache atomically via a unique sibling temp file and rename.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let never = AtomicBool::new(false);
        let _ = self.save_checked(path, &never)?;
        Ok(())
    }

    /// Writes and fsyncs a sibling temp file, then atomically renames it into
    /// `path` only if `cancel` is still false right before rename (R3-5).
    /// Returns `Ok(true)` when published and `Ok(false)` when aborted cleanly.
    fn save_checked(&self, path: &Path, cancel: &AtomicBool) -> std::io::Result<bool> {
        if cancel.load(Ordering::SeqCst) {
            return Ok(false);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&body)?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        drop(f);
        if cancel.load(Ordering::SeqCst) {
            let _ = fs::remove_file(&tmp);
            return Ok(false);
        }
        fs::rename(&tmp, path)?;
        Ok(true)
    }

    /// Atomically loads the latest cache on disk, upserts `entry`, and saves it
    /// under a process-wide lock so concurrent engine probes never race.
    pub fn record(path: &Path, entry: ProbeEntry) -> std::io::Result<()> {
        let never = AtomicBool::new(false);
        let _ = Self::record_checked(path, entry, &never)?;
        Ok(())
    }

    /// Like [`Self::record`], but aborts before publication if `cancel` flips
    /// true while waiting for the cache lock or during disk sync (R3-5).
    pub fn record_checked(
        path: &Path,
        entry: ProbeEntry,
        cancel: &AtomicBool,
    ) -> std::io::Result<bool> {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        if cancel.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let mut cache = Self::load(path);
        cache.upsert(entry);
        cache.save_checked(path, cancel)
    }

    /// Returns the entry matching `key`, when present.
    pub fn get(&self, key: &ProbeKey) -> Option<&ProbeEntry> {
        self.entries.iter().find(|e| &e.key == key)
    }

    /// Inserts or updates the entry for `entry.key`.
    pub fn upsert(&mut self, entry: ProbeEntry) {
        if let Some(slot) = self.entries.iter_mut().find(|e| e.key == entry.key) {
            *slot = entry;
        } else {
            self.entries.push(entry);
        }
    }
}

/// Decides the winning backend from measured warm Vulkan and CPU wall times.
pub fn choose_winner(cpu_ms: f64, vulkan_ms: f64) -> Backend {
    if cpu_ms.is_finite()
        && vulkan_ms.is_finite()
        && cpu_ms > 0.0
        && vulkan_ms > 0.0
        && vulkan_ms <= cpu_ms * VULKAN_MARGIN
    {
        Backend::Vulkan
    } else {
        Backend::Cpu
    }
}

/// Human-readable reason string for `LoadedResult::reason`, `speech.engines`,
/// `tier_reason`, and `dettivo doctor`.
pub fn format_reason(entry: &ProbeEntry) -> String {
    match entry.winner {
        Backend::Cpu if entry.cpu_ms <= entry.vulkan_ms => format!(
            "CPU faster than integrated GPU {} ({:.0} ms CPU vs {:.0} ms Vulkan, auto probe)",
            entry.device_name, entry.cpu_ms, entry.vulkan_ms
        ),
        Backend::Cpu => format!(
            "CPU kept over integrated GPU {} ({:.0} ms CPU vs {:.0} ms Vulkan; Vulkan missed 15% margin, auto probe)",
            entry.device_name, entry.cpu_ms, entry.vulkan_ms
        ),
        Backend::Vulkan => format!(
            "integrated GPU {} faster than CPU ({:.0} ms Vulkan vs {:.0} ms CPU, auto probe)",
            entry.device_name, entry.vulkan_ms, entry.cpu_ms
        ),
        Backend::Cuda => format!("CUDA selected ({})", entry.device_name),
    }
}

/// Builds the current machine/model/engine [`ProbeKey`].
pub fn current_key(
    binary: &str,
    binary_path: Option<&Path>,
    model: &str,
    load_profile: &str,
    gpu_name: &str,
) -> ProbeKey {
    let bin_sig = binary_path
        .map(file_identity)
        .unwrap_or_else(|| "unknown".into());
    ProbeKey {
        engine: binary.to_string(),
        engine_version: format!("{}|{bin_sig}", env!("CARGO_PKG_VERSION")),
        model_identity: file_identity(Path::new(model)),
        load_profile: load_profile.to_string(),
        cpu_model: cpu_model(),
        gpu_name: gpu_name.to_string(),
        gpu_topology: gpu_topology(),
        driver_fingerprint: driver_fingerprint_from_env(),
    }
}

/// Builds the serving load profile string for `ProbeKey::load_profile`: empty
/// for speech engines, and `ctx=<n>;lora=<file_identity>` for the LLM engine
/// so changing context length or LoRA re-validates Vulkan at the new footprint.
pub fn llm_load_profile(context_length: Option<u32>, lora: Option<&str>) -> String {
    let ctx = context_length
        .map(|n| n.to_string())
        .unwrap_or_else(|| "default".into());
    let lora_sig = lora
        .map(|p| file_identity(Path::new(p)))
        .unwrap_or_default();
    format!("ctx={ctx};lora={lora_sig}")
}

/// Current Unix timestamp in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "probe_cache_tests.rs"]
mod tests;
