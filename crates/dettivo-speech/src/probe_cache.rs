//! Persistent cache for the integrated-GPU vs CPU auto-backend probe.
//!
//! Stored under `$XDG_CACHE_HOME/dettivo/backend-probe.json` and keyed on
//! engine binary, engine binary identity, model identity, CPU model, GPU PCI
//! topology (plus `GGML_VK_VISIBLE_DEVICES`), and Vulkan ICD/driver files so
//! hardware, driver, model, or engine updates invalidate automatically.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dettivo_engine_proto::Backend;
use dettivo_engine_proto::backend::ICD_DIRS;
use serde::{Deserialize, Serialize};

use crate::engines::{LLM_BINARY, PARAKEET_BINARY, WHISPER_BINARY};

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeKey {
    /// Engine binary name (`dettivo-engine-parakeet`, ...).
    pub engine: String,
    /// Package version plus engine binary size/mtime.
    pub engine_version: String,
    /// Canonical model path plus size/mtime.
    pub model_identity: String,
    /// CPU model string from `/proc/cpuinfo`.
    pub cpu_model: String,
    /// Sorted PCI display controller IDs plus `GGML_VK_VISIBLE_DEVICES`.
    pub gpu_topology: String,
    /// Sorted ICD manifests and referenced driver `.so` sizes/mtimes.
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
        fs::rename(&tmp, path)
    }

    /// Atomically loads the latest cache on disk, upserts `entry`, and saves it
    /// under a process-wide lock so concurrent engine probes never race.
    pub fn record(path: &Path, entry: ProbeEntry) -> std::io::Result<()> {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut cache = Self::load(path);
        cache.upsert(entry);
        cache.save(path)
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
        Backend::Cpu => format!(
            "CPU faster than integrated GPU {} ({:.0} ms CPU vs {:.0} ms Vulkan, auto probe)",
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
pub fn current_key(binary: &str, binary_path: Option<&Path>, model: &str) -> ProbeKey {
    let bin_sig = binary_path
        .map(file_identity)
        .unwrap_or_else(|| "unknown".into());
    ProbeKey {
        engine: binary.to_string(),
        engine_version: format!("{}|{bin_sig}", env!("CARGO_PKG_VERSION")),
        model_identity: file_identity(Path::new(model)),
        cpu_model: cpu_model(),
        gpu_topology: gpu_topology(),
        driver_fingerprint: driver_fingerprint(&ICD_DIRS),
    }
}

/// Current Unix timestamp in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file_identity(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match fs::metadata(&canonical) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{}:{}:{mtime}", canonical.display(), m.len())
        }
        Err(_) => canonical.display().to_string(),
    }
}

fn cpu_model() -> String {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| v.trim().to_string())
        })
        .unwrap_or_else(|| "unknown".into())
}

/// Sorted PCI display controller vendor:device pairs plus any explicit
/// `GGML_VK_VISIBLE_DEVICES` mask, so adding a discrete GPU or changing device
/// visibility invalidates cached integrated-GPU decisions.
fn gpu_topology() -> String {
    let mut devs = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") {
        for entry in entries.flatten() {
            let dir = entry.path();
            let class = fs::read_to_string(dir.join("class")).unwrap_or_default();
            if !class.trim().starts_with("0x03") {
                continue;
            }
            let vendor = fs::read_to_string(dir.join("vendor")).unwrap_or_default();
            let device = fs::read_to_string(dir.join("device")).unwrap_or_default();
            devs.push(format!("{}:{}", vendor.trim(), device.trim()));
        }
    }
    devs.sort();
    let visible = std::env::var("GGML_VK_VISIBLE_DEVICES").unwrap_or_default();
    format!("pci={};vk_visible={visible}", devs.join(","))
}

/// Fingerprints the active Vulkan ICD manifests and the driver shared libraries
/// they reference, honouring `VK_DRIVER_FILES` and `VK_ICD_FILENAMES` when set.
fn driver_fingerprint(icd_dirs: &[&str]) -> String {
    let mut items = Vec::new();
    let override_env = std::env::var("VK_DRIVER_FILES")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|v| ("VK_DRIVER_FILES", v))
        .or_else(|| {
            std::env::var("VK_ICD_FILENAMES")
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| ("VK_ICD_FILENAMES", v))
        });
    if let Some((var, value)) = override_env {
        items.push(format!("env:{var}={value}"));
        for raw in value.split(':').filter(|s| !s.is_empty()) {
            let path = Path::new(raw);
            if path.is_dir() {
                fingerprint_icd_dir(path, &mut items);
            } else {
                fingerprint_icd_manifest(path, &mut items);
            }
        }
    } else {
        for dir in icd_dirs {
            fingerprint_icd_dir(Path::new(dir), &mut items);
        }
    }
    items.sort();
    items.dedup();
    items.join("|")
}

fn fingerprint_icd_dir(dir: &Path, items: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            fingerprint_icd_manifest(&path, items);
        }
    }
}

fn fingerprint_icd_manifest(path: &Path, items: &mut Vec<String>) {
    items.push(file_identity(path));
    if let Ok(text) = fs::read_to_string(path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(lib) = val["ICD"]["library_path"].as_str()
    {
        let lib_path = PathBuf::from(lib);
        if lib_path.is_absolute() {
            items.push(file_identity(&lib_path));
        } else if let Some(resolved) = ["/usr/lib", "/usr/lib64"]
            .iter()
            .map(|base| Path::new(base).join(lib))
            .find(|p| p.exists())
        {
            items.push(file_identity(&resolved));
        } else {
            items.push(format!("lib:{lib}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_key(model: &str) -> ProbeKey {
        ProbeKey {
            engine: PARAKEET_BINARY.into(),
            engine_version: "0.6.1|bin:1:2".into(),
            model_identity: model.into(),
            cpu_model: "AMD Ryzen 9 9950X3D".into(),
            gpu_topology: "pci=0x1002:0x164e;vk_visible=".into(),
            driver_fingerprint: "/usr/share/vulkan/icd.d/radeon_icd.json:100:1".into(),
        }
    }

    #[test]
    fn vulkan_needs_the_clear_margin_to_beat_cpu() {
        // Real ymir / thor 610M ratios -> CPU
        assert_eq!(choose_winner(150.7, 266.1), Backend::Cpu);
        assert_eq!(choose_winner(6148.0, 6009.0), Backend::Cpu);
        assert_eq!(choose_winner(1697.0, 2988.0), Backend::Cpu);
        // Boundary: 85% exactly wins Vulkan, 86% keeps CPU
        assert_eq!(choose_winner(100.0, 85.0), Backend::Vulkan);
        assert_eq!(choose_winner(100.0, 86.0), Backend::Cpu);
        // Real artemis 8060S ratios -> Vulkan
        assert_eq!(choose_winner(116.7, 44.4), Backend::Vulkan);
        assert_eq!(choose_winner(5559.0, 347.3), Backend::Vulkan);
        assert_eq!(choose_winner(967.0, 443.8), Backend::Vulkan);
        // Degenerate inputs stay safely on CPU
        assert_eq!(choose_winner(0.0, 10.0), Backend::Cpu);
        assert_eq!(choose_winner(100.0, f64::NAN), Backend::Cpu);
    }

    #[test]
    fn cache_round_trips_and_replaces_matching_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE);
        assert!(ProbeCache::load(&path).entries.is_empty());

        let mut cache = ProbeCache::default();
        let key = sample_key("/models/parakeet.gguf:100:1");
        cache.upsert(ProbeEntry {
            key: key.clone(),
            winner: Backend::Cpu,
            device_name: "AMD Radeon 610M".into(),
            cpu_ms: 150.0,
            vulkan_ms: 266.0,
            probed_unix: 10,
        });
        cache.save(&path).unwrap();

        let mut loaded = ProbeCache::load(&path);
        let hit = loaded.get(&key).expect("cached entry");
        assert_eq!(hit.winner, Backend::Cpu);
        assert!(format_reason(hit).contains("CPU faster than integrated GPU"));

        // Different model misses
        assert!(
            loaded
                .get(&sample_key("/models/other.gguf:100:1"))
                .is_none()
        );

        // Updating same key replaces in place
        loaded.upsert(ProbeEntry {
            key: key.clone(),
            winner: Backend::Vulkan,
            device_name: "AMD Radeon 8060S".into(),
            cpu_ms: 117.0,
            vulkan_ms: 44.0,
            probed_unix: 20,
        });
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.get(&key).unwrap().winner, Backend::Vulkan);
        assert!(
            format_reason(loaded.get(&key).unwrap())
                .contains("integrated GPU AMD Radeon 8060S faster")
        );
    }

    #[test]
    fn corrupt_or_unknown_schema_cache_falls_back_to_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE);
        fs::write(&path, "not valid json").unwrap();
        assert!(ProbeCache::load(&path).entries.is_empty());
        fs::write(&path, r#"{"schema_version":999,"entries":[]}"#).unwrap();
        assert!(ProbeCache::load(&path).entries.is_empty());
    }
}
