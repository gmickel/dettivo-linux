//! Backend selection (FR-E9), shared by the ggml engines: Vulkan when the
//! build carries the Vulkan backend, a device is installed and CPU was not
//! forced; CPU otherwise, with the reason reported in `loaded` and by
//! `dettivo doctor`. `auto` falls back to the CPU with the reason;
//! `vulkan` is Vulkan or a refusal, never a quiet CPU load.

use std::path::{Path, PathBuf};

use crate::messages::{Backend, BackendPreference};
use serde::{Deserialize, Serialize};

/// Child environment variable set by a supervisor that understands the
/// optional `device_kind` and `device_name` fields on `LoadedResult`.
/// When unset (e.g. an older daemon spawning a newly upgraded engine binary
/// during a package upgrade before daemon restart), engines omit those
/// fields so strict decoders stay compatible.
pub const DEVICE_METADATA_ENV: &str = "DETTIVO_ENGINE_DEVICE_METADATA";

/// True when the spawning supervisor opted into `device_kind` / `device_name`
/// metadata on `LoadedResult`.
pub fn client_supports_device_metadata() -> bool {
    std::env::var_os(DEVICE_METADATA_ENV).is_some_and(|v| v == "1")
}

/// The hardware class of the compute device an engine loaded onto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    /// Dedicated discrete GPU.
    Discrete,
    /// Integrated GPU sharing host memory.
    Integrated,
    /// Host CPU.
    Cpu,
}

/// Where the Vulkan loader finds installable client drivers: the
/// distribution's directories, and the one NixOS links its drivers into.
pub const ICD_DIRS: [&str; 3] = [
    "/usr/share/vulkan/icd.d",
    "/etc/vulkan/icd.d",
    "/run/opengl-driver/share/vulkan/icd.d",
];

/// The reason given when none of [`ICD_DIRS`] holds a driver.
pub const NO_VULKAN_DEVICE: &str = "no Vulkan device (no ICD under /usr/share/vulkan/icd.d, /etc/vulkan/icd.d or /run/opengl-driver/share/vulkan/icd.d)";

/// True when a Vulkan installable client driver manifest is present, checking
/// `VK_DRIVER_FILES`, `VK_ICD_FILENAMES`, `VK_ADD_DRIVER_FILES`, and standard
/// XDG / system loader directories.
pub fn vulkan_device_present() -> bool {
    let list_has_manifest = |val: &str| {
        val.split(':').filter(|s| !s.is_empty()).any(|raw| {
            let p = Path::new(raw);
            if p.is_dir() {
                dir_has_json(p)
            } else {
                p.is_file()
            }
        })
    };
    for var in ["VK_DRIVER_FILES", "VK_ICD_FILENAMES"] {
        if let Ok(val) = std::env::var(var)
            && !val.is_empty()
        {
            return list_has_manifest(&val);
        }
    }
    if let Ok(add) = std::env::var("VK_ADD_DRIVER_FILES")
        && !add.is_empty()
        && list_has_manifest(&add)
    {
        return true;
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(xdg_cfg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg_cfg.is_empty()
    {
        dirs.push(PathBuf::from(xdg_cfg).join("vulkan/icd.d"));
    } else if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        dirs.push(PathBuf::from(home).join(".config/vulkan/icd.d"));
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME")
        && !xdg_data.is_empty()
    {
        dirs.push(PathBuf::from(xdg_data).join("vulkan/icd.d"));
    } else if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        dirs.push(PathBuf::from(home).join(".local/share/vulkan/icd.d"));
    }
    for env_list in ["XDG_CONFIG_DIRS", "XDG_DATA_DIRS"] {
        if let Ok(raw) = std::env::var(env_list) {
            for entry in raw.split(':').filter(|s| !s.is_empty()) {
                dirs.push(PathBuf::from(entry).join("vulkan/icd.d"));
            }
        }
    }
    dirs.push(PathBuf::from("/usr/local/etc/vulkan/icd.d"));
    dirs.push(PathBuf::from("/usr/local/share/vulkan/icd.d"));
    dirs.extend(ICD_DIRS.iter().map(PathBuf::from));
    dirs.iter().any(|d| dir_has_json(d))
}

fn dir_has_json(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
        })
        .unwrap_or(false)
}

/// Decides the backend to try first and why; `vulkan_built_in` says
/// whether the calling binary was compiled with ggml's Vulkan backend, and
/// `vulkan_available` says whether a Vulkan device is available (either from
/// ggml enumeration in Vulkan builds or [`vulkan_device_present`]).
/// `auto` answers the CPU with the reason when Vulkan is out; `vulkan`
/// answers `Err` with that reason instead, so the load fails rather
/// than running on the CPU under a preference that asked for the GPU.
/// `DETTIVO_FORCE_CPU=1` (the QA switch) wins over both.
pub fn choose_with_vulkan(
    preference: BackendPreference,
    force_cpu: bool,
    vulkan_built_in: bool,
    vulkan_available: bool,
) -> Result<(Backend, String), String> {
    if force_cpu {
        return Ok((Backend::Cpu, "DETTIVO_FORCE_CPU=1".into()));
    }
    if preference == BackendPreference::Cuda {
        return Err("this ggml engine does not support the CUDA provider".into());
    }
    let vulkan_out = if preference == BackendPreference::Cpu {
        return Ok((Backend::Cpu, "backend_preference = cpu".into()));
    } else if !vulkan_built_in {
        Some("this build has no Vulkan backend".to_string())
    } else if !vulkan_available {
        Some(NO_VULKAN_DEVICE.into())
    } else {
        None
    };
    match (vulkan_out, preference) {
        (None, _) => Ok((
            Backend::Vulkan,
            "Vulkan backend built in and a device is installed".into(),
        )),
        (Some(why), BackendPreference::Vulkan) => Err(why),
        (Some(why), _) => Ok((Backend::Cpu, why)),
    }
}

/// Decides the backend to try first using [`vulkan_device_present`] for device
/// availability. Vulkan-enabled engines that enumerate devices through ggml
/// should call [`choose_with_vulkan`] so custom loader paths work even without
/// files in [`ICD_DIRS`].
pub fn choose(
    preference: BackendPreference,
    force_cpu: bool,
    vulkan_built_in: bool,
) -> Result<(Backend, String), String> {
    choose_with_vulkan(
        preference,
        force_cpu,
        vulkan_built_in,
        vulkan_device_present(),
    )
}

/// CPU threads a speech engine runs on when the GPU does the heavy work
/// and the load names no count (ADR 0085): only the decoder and the
/// glue run on the CPU there, and more workers only spin.
pub const GPU_THREADS: u32 = 4;

/// The CPU threads for a speech engine's inference: the load's `threads`
/// when it names a count, `GPU_THREADS` on a GPU backend, else the core
/// count capped at eight.
pub fn speech_threads(requested: Option<u32>, backend: Backend) -> i32 {
    let count = match requested.filter(|n| *n > 0) {
        Some(n) => n,
        None if backend != Backend::Cpu => GPU_THREADS,
        None => std::thread::available_parallelism()
            .map(|n| n.get().min(8) as u32)
            .unwrap_or(4),
    };
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// Ranks GPU candidates from an enumeration of `(device, kind, memory_total)`:
/// discrete GPUs come before integrated GPUs, ties break by largest total
/// memory (preserving input order on equal ties), and CPU entries are dropped.
pub fn rank_gpus<T>(devices: impl IntoIterator<Item = (T, DeviceKind, u64)>) -> Vec<T> {
    let mut ranked: Vec<(T, bool, u64)> = devices
        .into_iter()
        .filter(|(_, kind, _)| matches!(kind, DeviceKind::Discrete | DeviceKind::Integrated))
        .map(|(dev, kind, mem)| (dev, kind == DeviceKind::Discrete, mem))
        .collect();
    ranked.sort_by_key(|a| std::cmp::Reverse((a.1, a.2)));
    ranked.into_iter().map(|(dev, _, _)| dev).collect()
}

/// Picks the top-ranked GPU from [`rank_gpus`].
pub fn pick_best_gpu<T>(devices: impl IntoIterator<Item = (T, DeviceKind, u64)>) -> Option<T> {
    rank_gpus(devices).into_iter().next()
}

/// The refusal an engine answers when `backend_preference = vulkan` and
/// the load did not land on a Vulkan device: the reason, never a CPU
/// result.
pub fn strict_vulkan_refused(why: &str) -> String {
    format!("backend_preference = vulkan but the load did not run on Vulkan: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forced_cpu_and_cpu_preference_win() {
        assert_eq!(
            choose(BackendPreference::Auto, true, true).unwrap().0,
            Backend::Cpu
        );
        assert_eq!(
            choose(BackendPreference::Vulkan, true, true).unwrap().0,
            Backend::Cpu
        );
        let (b, why) = choose(BackendPreference::Cpu, false, true).unwrap();
        assert_eq!(b, Backend::Cpu);
        assert!(why.contains("cpu"));
    }

    #[test]
    fn auto_reports_why_when_vulkan_is_out() {
        let (b, why) = choose(BackendPreference::Auto, false, false).unwrap();
        assert_eq!(b, Backend::Cpu);
        assert!(why.contains("no Vulkan backend"));
        let (b, why) = choose(BackendPreference::Auto, false, true).unwrap();
        if !vulkan_device_present() {
            assert_eq!(b, Backend::Cpu);
            assert!(why.contains("no Vulkan device"));
        } else {
            assert_eq!(b, Backend::Vulkan);
        }
    }

    #[test]
    fn a_vulkan_preference_is_vulkan_or_a_refusal_never_the_cpu() {
        let why = choose(BackendPreference::Vulkan, false, false).unwrap_err();
        assert!(why.contains("no Vulkan backend"), "{why}");
        match choose(BackendPreference::Vulkan, false, true) {
            Ok((b, _)) => {
                assert_eq!(b, Backend::Vulkan);
                assert!(vulkan_device_present());
            }
            Err(why) => {
                assert!(why.contains("no Vulkan device"), "{why}");
                assert!(!vulkan_device_present());
            }
        }
        assert!(strict_vulkan_refused("x").contains("backend_preference = vulkan"));
    }

    #[test]
    fn a_named_thread_count_wins_and_the_gpu_takes_its_own_default() {
        assert_eq!(speech_threads(Some(3), Backend::Vulkan), 3);
        assert_eq!(speech_threads(Some(3), Backend::Cpu), 3);
        assert_eq!(speech_threads(None, Backend::Vulkan), GPU_THREADS as i32);
        assert_eq!(speech_threads(Some(0), Backend::Vulkan), GPU_THREADS as i32);
        assert!((1..=8).contains(&speech_threads(None, Backend::Cpu)));
    }

    #[test]
    fn rank_gpus_orders_discrete_before_integrated_then_most_memory() {
        let ranked = rank_gpus([
            ("igpu-small", DeviceKind::Integrated, 512),
            ("igpu-huge", DeviceKind::Integrated, 128_000),
            ("cpu", DeviceKind::Cpu, 256_000),
            ("dgpu-small", DeviceKind::Discrete, 8_000),
            ("dgpu-large", DeviceKind::Discrete, 24_000),
        ]);
        assert_eq!(
            ranked,
            vec!["dgpu-large", "dgpu-small", "igpu-huge", "igpu-small"]
        );
        assert_eq!(pick_best_gpu([("cpu", DeviceKind::Cpu, 64_000)]), None);
    }
}
