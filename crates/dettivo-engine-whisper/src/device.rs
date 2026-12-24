//! ggml GPU device discovery for Whisper: prefers discrete GPUs over
//! integrated GPUs, breaking ties by total device memory, and reports
//! the `whisper.cpp` GPU index, device kind and description.

use dettivo_engine_proto::DeviceKind;

/// One GPU candidate in ggml's device registry, indexed as `whisper.cpp`
/// counts `GPU` and `IGPU` devices for `WhisperContextParameters::gpu_device`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDevice {
    /// Zero-based index among ggml GPU/IGPU devices (`params.gpu_device`).
    pub index: i32,
    /// Discrete or integrated.
    pub kind: DeviceKind,
    /// Backend description (e.g. `"NVIDIA GeForce RTX 4090"`).
    pub name: String,
    /// Total device memory reported by ggml, in bytes.
    pub memory_total: u64,
}

/// Lists every GPU in ggml's Vulkan build ranked discrete-first, then by
/// largest total memory. Returns an empty list in CPU-only builds.
#[cfg(feature = "vulkan")]
#[allow(unsafe_code, reason = "queries ggml's static device registry")]
pub fn ranked_gpus() -> Vec<GpuDevice> {
    use std::ffi::{CStr, c_char, c_int, c_void};

    const GGML_BACKEND_DEVICE_TYPE_GPU: c_int = 1;
    const GGML_BACKEND_DEVICE_TYPE_IGPU: c_int = 2;

    unsafe extern "C" {
        fn ggml_backend_dev_count() -> usize;
        fn ggml_backend_dev_get(index: usize) -> *mut c_void;
        fn ggml_backend_dev_type(device: *mut c_void) -> c_int;
        fn ggml_backend_dev_description(device: *mut c_void) -> *const c_char;
        fn ggml_backend_dev_memory(device: *mut c_void, free: *mut usize, total: *mut usize);
    }

    let mut gpus = Vec::new();
    let mut gpu_index = 0i32;
    // SAFETY: ggml's static registry initializes on first call and owns
    // every returned device handle and description string for the process.
    unsafe {
        for i in 0..ggml_backend_dev_count() {
            let dev = ggml_backend_dev_get(i);
            if dev.is_null() {
                continue;
            }
            let kind = match ggml_backend_dev_type(dev) {
                GGML_BACKEND_DEVICE_TYPE_GPU => DeviceKind::Discrete,
                GGML_BACKEND_DEVICE_TYPE_IGPU => DeviceKind::Integrated,
                _ => continue,
            };
            let desc = ggml_backend_dev_description(dev);
            let name = if desc.is_null() {
                format!("Vulkan{gpu_index}")
            } else {
                CStr::from_ptr(desc).to_string_lossy().into_owned()
            };
            let (mut free, mut total) = (0usize, 0usize);
            ggml_backend_dev_memory(dev, &mut free, &mut total);
            gpus.push((
                GpuDevice {
                    index: gpu_index,
                    kind,
                    name,
                    memory_total: total as u64,
                },
                kind,
                total as u64,
            ));
            gpu_index += 1;
        }
    }
    dettivo_engine_proto::backend::rank_gpus(gpus)
}

/// Without the Vulkan feature no GPU device enumerates.
#[cfg(not(feature = "vulkan"))]
pub fn ranked_gpus() -> Vec<GpuDevice> {
    Vec::new()
}

/// Ranked GPU devices formatted for the `devices` wire response.
pub fn device_infos() -> Vec<dettivo_engine_proto::DeviceInfo> {
    ranked_gpus()
        .into_iter()
        .map(|g| dettivo_engine_proto::DeviceInfo {
            kind: g.kind,
            name: g.name,
            memory_total: g.memory_total,
        })
        .collect()
}

/// True when the last `whisper_init_state` on this thread actually initialized
/// a GPU/IGPU ggml backend (never silently fell back to CPU).
#[allow(unsafe_code, reason = "queries Dettivo's whisper.cpp state patch")]
pub fn last_state_used_gpu() -> bool {
    unsafe extern "C" {
        fn dettivo_whisper_last_state_uses_gpu() -> std::ffi::c_int;
    }
    // SAFETY: reads a thread-local int set synchronously by `whisper_init_state`.
    unsafe { dettivo_whisper_last_state_uses_gpu() != 0 }
}
