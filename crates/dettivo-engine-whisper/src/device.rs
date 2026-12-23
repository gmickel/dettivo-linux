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

/// The best GPU in ggml's Vulkan build, plus the total number of GPU/IGPU
/// devices enumerated. Returns `(None, 0)` in CPU-only builds.
#[cfg(feature = "vulkan")]
#[allow(unsafe_code, reason = "queries ggml's static device registry")]
pub fn best_gpu() -> (Option<GpuDevice>, usize) {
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

    let mut candidates = Vec::new();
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
            candidates.push((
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
    let count = candidates.len();
    let best = dettivo_engine_proto::backend::pick_best_gpu(candidates);
    (best, count)
}

/// Without the Vulkan feature no GPU device enumerates.
#[cfg(not(feature = "vulkan"))]
pub fn best_gpu() -> (Option<GpuDevice>, usize) {
    (None, 0)
}
