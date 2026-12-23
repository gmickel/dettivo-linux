//! Persistent cache for the integrated-GPU vs CPU auto-backend probe.
//!
//! Stored under `$XDG_CACHE_HOME/dettivo/backend-probe.json` and keyed on
//! engine binary, engine binary identity, model identity, CPU model, GPU
//! device name, GPU PCI topology (plus `GGML_VK_VISIBLE_DEVICES`), and active
//! Vulkan ICD manifests plus referenced driver libraries so hardware, driver,
//! model, or engine updates invalidate automatically.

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
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProbeKey {
    /// Engine binary name (`dettivo-engine-parakeet`, ...).
    pub engine: String,
    /// Package version plus engine binary size/mtime.
    pub engine_version: String,
    /// Canonical model path plus size/mtime.
    pub model_identity: String,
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
    gpu_name: &str,
) -> ProbeKey {
    let bin_sig = binary_path
        .map(file_identity)
        .unwrap_or_else(|| "unknown".into());
    ProbeKey {
        engine: binary.to_string(),
        engine_version: format!("{}|{bin_sig}", env!("CARGO_PKG_VERSION")),
        model_identity: file_identity(Path::new(model)),
        cpu_model: cpu_model(),
        gpu_name: gpu_name.to_string(),
        gpu_topology: gpu_topology(),
        driver_fingerprint: driver_fingerprint_from_env(),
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

fn driver_fingerprint_from_env() -> String {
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
    let add_drivers = std::env::var("VK_ADD_DRIVER_FILES")
        .ok()
        .filter(|v| !v.is_empty());
    let select = std::env::var("VK_LOADER_DRIVERS_SELECT")
        .ok()
        .filter(|v| !v.is_empty());
    let disable = std::env::var("VK_LOADER_DRIVERS_DISABLE")
        .ok()
        .filter(|v| !v.is_empty());
    let ld_library_path = std::env::var("LD_LIBRARY_PATH").ok();
    driver_fingerprint_with(
        override_env.as_ref().map(|(k, v)| (*k, v.as_str())),
        add_drivers.as_deref(),
        select.as_deref(),
        disable.as_deref(),
        &default_icd_dirs(),
        ld_library_path.as_deref(),
    )
}

fn default_icd_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    if let Ok(xdg_cfg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg_cfg.is_empty()
    {
        push(PathBuf::from(xdg_cfg).join("vulkan/icd.d"));
    } else if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        push(PathBuf::from(home).join(".config/vulkan/icd.d"));
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME")
        && !xdg_data.is_empty()
    {
        push(PathBuf::from(xdg_data).join("vulkan/icd.d"));
    } else if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        push(PathBuf::from(home).join(".local/share/vulkan/icd.d"));
    }
    if let Ok(cfgs) = std::env::var("XDG_CONFIG_DIRS") {
        for raw in cfgs.split(':').filter(|s| !s.is_empty()) {
            push(PathBuf::from(raw).join("vulkan/icd.d"));
        }
    }
    push(PathBuf::from("/usr/local/etc/vulkan/icd.d"));
    push(PathBuf::from("/etc/vulkan/icd.d"));
    push(PathBuf::from("/usr/local/share/vulkan/icd.d"));
    if let Ok(datas) = std::env::var("XDG_DATA_DIRS") {
        for raw in datas.split(':').filter(|s| !s.is_empty()) {
            push(PathBuf::from(raw).join("vulkan/icd.d"));
        }
    }
    for dir in ICD_DIRS {
        push(PathBuf::from(dir));
    }
    dirs
}

/// Fingerprints the effective Vulkan ICD manifests and driver shared libraries
/// in loader search order (never scrambling override precedence), including
/// additive manifests (`VK_ADD_DRIVER_FILES`) and loader driver filters.
fn driver_fingerprint_with(
    override_env: Option<(&str, &str)>,
    add_drivers: Option<&str>,
    drivers_select: Option<&str>,
    drivers_disable: Option<&str>,
    icd_dirs: &[PathBuf],
    ld_library_path: Option<&str>,
) -> String {
    let mut items = Vec::new();
    if let Some(sel) = drivers_select {
        items.push(format!("env:VK_LOADER_DRIVERS_SELECT={sel}"));
    }
    if let Some(dis) = drivers_disable {
        items.push(format!("env:VK_LOADER_DRIVERS_DISABLE={dis}"));
    }
    if let Some((var, value)) = override_env {
        items.push(format!("env:{var}={value}"));
        fingerprint_icd_list(value, ld_library_path, &mut items);
    } else {
        if let Some(add) = add_drivers {
            items.push(format!("env:VK_ADD_DRIVER_FILES={add}"));
            fingerprint_icd_list(add, ld_library_path, &mut items);
        }
        for dir in icd_dirs {
            fingerprint_icd_dir(dir, ld_library_path, &mut items);
        }
    }
    items.join("|")
}

fn fingerprint_icd_list(value: &str, ld_library_path: Option<&str>, items: &mut Vec<String>) {
    for raw in value.split(':').filter(|s| !s.is_empty()) {
        let path = Path::new(raw);
        if path.is_dir() {
            fingerprint_icd_dir(path, ld_library_path, items);
        } else {
            fingerprint_icd_manifest(path, ld_library_path, items);
        }
    }
}

fn fingerprint_icd_dir(dir: &Path, ld_library_path: Option<&str>, items: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();
    for path in paths {
        fingerprint_icd_manifest(&path, ld_library_path, items);
    }
}

fn fingerprint_icd_manifest(path: &Path, ld_library_path: Option<&str>, items: &mut Vec<String>) {
    items.push(file_identity(path));
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let Some(lib) = val["ICD"]["library_path"].as_str() else {
        return;
    };
    let lib_path = PathBuf::from(lib);
    if lib_path.is_absolute() {
        items.push(file_identity(&lib_path));
    } else if lib.contains('/') {
        // Khronos Vulkan Loader spec: relative paths with a separator resolve
        // relative to the manifest's own directory.
        let resolved = path
            .parent()
            .map(|parent| parent.join(lib))
            .unwrap_or(lib_path);
        items.push(file_identity(&resolved));
    } else {
        // Bare soname (e.g. `libvulkan_radeon.so`): check manifest dir,
        // `LD_LIBRARY_PATH`, then standard system library directories.
        let mut search: Vec<PathBuf> = Vec::new();
        if let Some(parent) = path.parent() {
            search.push(parent.to_path_buf());
        }
        if let Some(ld) = ld_library_path {
            search.extend(ld.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
        }
        for std_dir in [
            "/usr/lib",
            "/usr/lib64",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib/aarch64-linux-gnu",
        ] {
            search.push(PathBuf::from(std_dir));
        }
        if let Some(resolved) = search.into_iter().map(|d| d.join(lib)).find(|p| p.exists()) {
            items.push(file_identity(&resolved));
        } else {
            items.push(format!("lib:{lib}"));
        }
    }
}

#[cfg(test)]
#[path = "probe_cache_tests.rs"]
mod tests;
