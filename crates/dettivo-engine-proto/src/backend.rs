//! Backend selection (FR-E9), shared by the ggml engines: Vulkan when the
//! build carries the Vulkan backend, a device is installed and CPU was not
//! forced; CPU otherwise, with the reason reported in `loaded` and by
//! `dettivo doctor`. `auto` falls back to the CPU with the reason;
//! `vulkan` is Vulkan or a refusal, never a quiet CPU load.

use std::path::Path;

use crate::messages::{Backend, BackendPreference};
use serde::{Deserialize, Serialize};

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

/// True when a Vulkan installable client driver is present.
pub fn vulkan_device_present() -> bool {
    ICD_DIRS.iter().any(|d| {
        std::fs::read_dir(Path::new(d))
            .map(|mut e| e.next().is_some())
            .unwrap_or(false)
    })
}

/// Decides the backend to try first and why; `vulkan_built_in` says
/// whether the calling binary was compiled with ggml's Vulkan backend.
/// `auto` answers the CPU with the reason when Vulkan is out; `vulkan`
/// answers `Err` with that reason instead, so the load fails rather
/// than running on the CPU under a preference that asked for the GPU.
/// `DETTIVO_FORCE_CPU=1` (the QA switch) wins over both.
pub fn choose(
    preference: BackendPreference,
    force_cpu: bool,
    vulkan_built_in: bool,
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
    } else if !vulkan_device_present() {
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

/// Picks the preferred GPU from an enumeration of `(device, kind, memory_total)`:
/// discrete GPUs rank ahead of integrated GPUs, then larger total memory wins,
/// and CPU entries are ignored.
pub fn pick_best_gpu<T>(devices: impl IntoIterator<Item = (T, DeviceKind, u64)>) -> Option<T> {
    devices
        .into_iter()
        .filter(|(_, kind, _)| matches!(kind, DeviceKind::Discrete | DeviceKind::Integrated))
        .max_by_key(|(_, kind, mem)| (*kind == DeviceKind::Discrete, *mem))
        .map(|(dev, _, _)| dev)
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
    fn best_gpu_prefers_discrete_over_integrated_then_most_memory() {
        let picked = pick_best_gpu([
            ("igpu-huge", DeviceKind::Integrated, 128_000),
            ("cpu", DeviceKind::Cpu, 256_000),
            ("dgpu-small", DeviceKind::Discrete, 8_000),
            ("dgpu-large", DeviceKind::Discrete, 24_000),
        ]);
        assert_eq!(picked, Some("dgpu-large"));
        assert_eq!(
            pick_best_gpu([
                ("igpu-small", DeviceKind::Integrated, 512),
                ("igpu-large", DeviceKind::Integrated, 16_000),
            ]),
            Some("igpu-large")
        );
        assert_eq!(pick_best_gpu([("cpu", DeviceKind::Cpu, 64_000)]), None);
    }
}
