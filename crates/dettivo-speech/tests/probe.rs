//! End-to-end integration tests for the supervisor's automatic integrated-GPU
//! vs CPU probe (ADR 0115): verifies discrete GPUs never probe, slow iGPUs
//! switch to CPU and cache, fast iGPUs stay on Vulkan and cache, cached CPU
//! winners skip Vulkan on subsequent loads, explicit `vulkan` skips probing,
//! and LLM probing uses `generate`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dettivo_engine_proto::{Backend, BackendPreference, DeviceKind};
use dettivo_speech::llm::{GenerateRequest, LlmEngine};
use dettivo_speech::probe_cache::{CACHE_FILE, ProbeCache};
use dettivo_speech::supervisor::{
    LLM_BINARY, PARAKEET_BINARY, ParakeetEngine, Settings, Supervisor,
};
use dettivo_speech::{PreloadSource, SttEngine};

/// Writes an executable Python engine speaking the Dettivo framed protocol
/// with configurable `device_kind`, CPU pass sleep, and Vulkan pass sleep,
/// recording every `load` preference in `loads.log`.
fn write_scripted_engine(
    dir: &Path,
    binary_name: &str,
    device_kind: &str,
    device_name: &str,
    cpu_delay_ms: u64,
    vk_delay_ms: u64,
) -> PathBuf {
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, struct, sys, time

DIR = os.path.dirname(os.path.abspath(__file__))
KIND = {device_kind:?}
NAME = {device_name:?}
CPU_S = {cpu_delay_ms} / 1000.0
VK_S = {vk_delay_ms} / 1000.0

def read_frame():
    b = sys.stdin.buffer.read(4)
    if len(b) < 4:
        return None
    (n,) = struct.unpack(">I", b)
    hdr = json.loads(sys.stdin.buffer.read(n).decode("utf-8"))
    for att in hdr.get("attachments", []):
        sys.stdin.buffer.read(att["bytes"])
    return hdr

def write_frame(hdr):
    raw = json.dumps(hdr).encode("utf-8")
    sys.stdout.buffer.write(struct.pack(">I", len(raw)) + raw)
    sys.stdout.buffer.flush()

backend = "cpu"
model = ""
while True:
    f = read_frame()
    if f is None:
        break
    fid = f["id"]
    name = f["name"]
    if name == "load":
        pref = f["payload"].get("backend_preference", "auto")
        model = f["payload"]["model"]
        with open(os.path.join(DIR, "loads.log"), "a") as log:
            log.write(pref + "\n")
        if pref == "cpu" or os.environ.get("DETTIVO_FORCE_CPU") == "1":
            backend = "cpu"
            payload = {{"model": model, "backend": "cpu", "reason": "cpu", "device_kind": "cpu"}}
        else:
            backend = "vulkan"
            payload = {{
                "model": model,
                "backend": "vulkan",
                "reason": "vulkan (" + NAME + ")",
                "device_kind": KIND,
                "device_name": NAME,
            }}
        write_frame({{"v": 1, "id": fid, "kind": "response", "name": "load", "payload": payload}})
    elif name == "recognize":
        time.sleep(CPU_S if backend == "cpu" else VK_S)
        write_frame({{
            "v": 1, "id": fid, "kind": "response", "name": "recognize",
            "payload": {{"text": "ok", "language": "en", "segments": [], "duration_ms": 4000, "backend": backend}}
        }})
    elif name == "generate":
        time.sleep(CPU_S if backend == "cpu" else VK_S)
        write_frame({{
            "v": 1, "id": fid, "kind": "response", "name": "generate",
            "payload": {{"text": "ok", "tokens": 32, "finish_reason": "stop", "backend": backend}}
        }})
    elif name == "unload":
        write_frame({{"v": 1, "id": fid, "kind": "response", "name": "unload", "payload": {{}}}})
    elif name == "status":
        write_frame({{
            "v": 1, "id": fid, "kind": "response", "name": "status",
            "payload": {{"loaded": bool(model), "model": model or None, "backend": backend, "busy": False}}
        }})
"#
    );
    let path = dir.join(binary_name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn loads_of(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("loads.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn slow_integrated_gpu_switches_to_cpu_caches_and_skips_vulkan_on_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("parakeet.gguf");
    fs::write(&model, b"dummy").unwrap();
    write_scripted_engine(
        dir.path(),
        PARAKEET_BINARY,
        "integrated",
        "AMD Radeon 610M",
        10,
        80,
    );
    let cache_path = dir.path().join(CACHE_FILE);

    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned());
    engine.preload(PreloadSource::Startup).unwrap();

    let status = sup.status(&[PARAKEET_BINARY])[0].clone();
    assert_eq!(status.backend, Some(Backend::Cpu));
    assert_eq!(status.device_kind, Some(DeviceKind::Cpu));
    assert!(status.warm, "CPU winner needs no warm-up");
    assert!(
        status
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("CPU faster than integrated GPU AMD Radeon 610M"),
        "{:?}",
        status.reason
    );
    assert_eq!(loads_of(dir.path()), ["auto", "cpu"]);

    let cache = ProbeCache::load(&cache_path);
    assert_eq!(cache.entries.len(), 1);
    assert_eq!(cache.entries[0].winner, Backend::Cpu);
    sup.shutdown();

    // Fresh supervisor with the same cache goes straight to CPU without touching Vulkan.
    fs::remove_file(dir.path().join("loads.log")).unwrap();
    let sup2 = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path),
        ..Settings::default()
    });
    let engine2 = ParakeetEngine::new(sup2.clone(), model.to_string_lossy().into_owned());
    engine2.preload(PreloadSource::Startup).unwrap();
    assert_eq!(loads_of(dir.path()), ["cpu"]);
    assert_eq!(
        sup2.status(&[PARAKEET_BINARY])[0].backend,
        Some(Backend::Cpu)
    );
    sup2.shutdown();
}

#[test]
fn fast_integrated_gpu_stays_on_vulkan_and_caches_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("parakeet.gguf");
    fs::write(&model, b"dummy").unwrap();
    write_scripted_engine(
        dir.path(),
        PARAKEET_BINARY,
        "integrated",
        "AMD Radeon 8060S",
        80,
        10,
    );
    let cache_path = dir.path().join(CACHE_FILE);

    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned());
    engine.preload(PreloadSource::Startup).unwrap();

    let status = sup.status(&[PARAKEET_BINARY])[0].clone();
    assert_eq!(status.backend, Some(Backend::Vulkan));
    assert_eq!(status.device_kind, Some(DeviceKind::Integrated));
    assert!(
        status
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("integrated GPU AMD Radeon 8060S faster than CPU"),
        "{:?}",
        status.reason
    );
    assert_eq!(loads_of(dir.path()), ["auto", "cpu", "auto"]);
    assert_eq!(
        ProbeCache::load(&cache_path).entries[0].winner,
        Backend::Vulkan
    );
    sup.shutdown();
}

#[test]
fn discrete_gpu_and_explicit_vulkan_never_probe_or_write_cache() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("parakeet.gguf");
    fs::write(&model, b"dummy").unwrap();
    write_scripted_engine(
        dir.path(),
        PARAKEET_BINARY,
        "discrete",
        "NVIDIA GeForce RTX 4090",
        5,
        80,
    );
    let cache_path = dir.path().join(CACHE_FILE);

    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned());
    engine.preload(PreloadSource::Startup).unwrap();
    assert_eq!(loads_of(dir.path()), ["auto"]);
    assert!(
        !cache_path.exists(),
        "discrete GPU must never write probe cache"
    );
    sup.shutdown();

    // Explicit `vulkan` on an integrated GPU also skips probing.
    let dir2 = tempfile::tempdir().unwrap();
    let model2 = dir2.path().join("parakeet.gguf");
    fs::write(&model2, b"dummy").unwrap();
    write_scripted_engine(
        dir2.path(),
        PARAKEET_BINARY,
        "integrated",
        "AMD Radeon 610M",
        5,
        80,
    );
    let cache2 = dir2.path().join(CACHE_FILE);
    let sup2 = Supervisor::new(Settings {
        directory: Some(dir2.path().to_path_buf()),
        probe_cache_path: Some(cache2.clone()),
        ..Settings::default()
    });
    let engine2 = ParakeetEngine::new(sup2.clone(), model2.to_string_lossy().into_owned())
        .with_backend(BackendPreference::Vulkan);
    engine2.preload(PreloadSource::Startup).unwrap();
    assert_eq!(loads_of(dir2.path()), ["vulkan"]);
    assert!(!cache2.exists(), "explicit vulkan must never probe");
    sup2.shutdown();
}

#[test]
fn llm_engine_probes_integrated_gpu_and_caches_cpu_winner() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("qwen3.gguf");
    fs::write(&model, b"dummy").unwrap();
    write_scripted_engine(
        dir.path(),
        LLM_BINARY,
        "integrated",
        "AMD Radeon 610M",
        10,
        80,
    );
    let cache_path = dir.path().join(CACHE_FILE);

    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let llm = LlmEngine::new(
        sup.clone(),
        model.to_string_lossy().into_owned(),
        BackendPreference::Auto,
        Some(1024),
    );
    let res = llm
        .generate(
            &GenerateRequest {
                system: None,
                user: "hi".into(),
                max_tokens: 8,
                temperature: 0.0,
                stop: vec![],
                raw: true,
            },
            Duration::from_secs(5),
        )
        .unwrap();
    assert_eq!(res.text, "ok");

    // Background probe completes shortly after the first uncached generate.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if ProbeCache::load(&cache_path).entries.len() == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let cache = ProbeCache::load(&cache_path);
    assert_eq!(cache.entries.len(), 1);
    assert_eq!(cache.entries[0].winner, Backend::Cpu);
    assert_eq!(sup.status(&[LLM_BINARY])[0].backend, Some(Backend::Cpu));
    sup.shutdown();
}
