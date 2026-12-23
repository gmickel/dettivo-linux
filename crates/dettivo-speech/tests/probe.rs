//! End-to-end integration tests for the supervisor's automatic integrated-GPU
//! vs CPU probe (ADR 0115): verifies discrete and hybrid machines never probe,
//! uncached integrated-only hosts load CPU directly (zero Vulkan load on the
//! serving path) and probe off-slot, fast iGPUs stage and warm Vulkan off-slot
//! before atomic promotion, slow iGPUs cache CPU and skip Vulkan on subsequent
//! starts, policy changes refresh diagnostics, terminal probe failures pin CPU
//! without retrying every take, yielding never strands work, and shutdown
//! aborts active probes.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dettivo_engine_proto::{Backend, BackendPreference, DeviceKind};
use dettivo_speech::llm::{GenerateRequest, LlmEngine};
use dettivo_speech::probe_cache::{CACHE_FILE, ProbeCache};
use dettivo_speech::supervisor::{
    LLM_BINARY, PARAKEET_BINARY, ParakeetEngine, Settings, Supervisor,
};
use dettivo_speech::{PreloadSource, SttEngine};

struct EngineSpec<'a> {
    binary_name: &'a str,
    devices_json: &'a str,
    load_kind: &'a str,
    load_name: &'a str,
    cpu_delay_ms: u64,
    vk_delay_ms: u64,
    vk_falls_back_to_cpu: bool,
}

fn write_scripted_engine(dir: &Path, spec: EngineSpec<'_>) -> PathBuf {
    let fallback_py = if spec.vk_falls_back_to_cpu {
        "True"
    } else {
        "False"
    };
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, struct, sys, time

DIR = os.path.dirname(os.path.abspath(__file__))
DEVICES = json.loads({devices_json:?})
KIND = {load_kind:?}
NAME = {load_name:?}
CPU_S = {cpu_delay_ms} / 1000.0
VK_S = {vk_delay_ms} / 1000.0
VK_FALLBACK = {fallback_py}
PID = os.getpid()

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
    if name == "devices":
        write_frame({{"v": 1, "id": fid, "kind": "response", "name": "devices", "payload": {{"devices": DEVICES}}}})
    elif name == "load":
        pref = f["payload"].get("backend_preference", "auto")
        ctx = f["payload"].get("context_length")
        model = f["payload"]["model"]
        with open(os.path.join(DIR, "loads.log"), "a") as log:
            log.write(f"{{PID}}:{{pref}}:{{ctx}}\n")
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
        reported = "cpu" if (backend == "vulkan" and VK_FALLBACK) else backend
        write_frame({{
            "v": 1, "id": fid, "kind": "response", "name": "recognize",
            "payload": {{"text": "ok", "language": "en", "segments": [], "duration_ms": 4000, "backend": reported}}
        }})
    elif name == "generate":
        time.sleep(CPU_S if backend == "cpu" else VK_S)
        reported = "cpu" if (backend == "vulkan" and VK_FALLBACK) else backend
        write_frame({{
            "v": 1, "id": fid, "kind": "response", "name": "generate",
            "payload": {{"text": "ok", "tokens": 32, "finish_reason": "stop", "backend": reported}}
        }})
    elif name == "unload":
        write_frame({{"v": 1, "id": fid, "kind": "response", "name": "unload", "payload": {{}}}})
    elif name == "status":
        write_frame({{
            "v": 1, "id": fid, "kind": "response", "name": "status",
            "payload": {{"loaded": bool(model), "model": model or None, "backend": backend, "busy": False}}
        }})
"#,
        devices_json = spec.devices_json,
        load_kind = spec.load_kind,
        load_name = spec.load_name,
        cpu_delay_ms = spec.cpu_delay_ms,
        vk_delay_ms = spec.vk_delay_ms,
        fallback_py = fallback_py,
    );
    let path = dir.join(spec.binary_name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn igpu_devices(name: &str) -> String {
    format!(r#"[{{"kind":"integrated","name":{name:?},"memory_total":536870912}}]"#)
}

fn discrete_devices(name: &str) -> String {
    format!(r#"[{{"kind":"discrete","name":{name:?},"memory_total":25769803776}}]"#)
}

fn hybrid_devices(dgpu: &str, igpu: &str) -> String {
    format!(
        r#"[{{"kind":"discrete","name":{dgpu:?},"memory_total":25769803776}},{{"kind":"integrated","name":{igpu:?},"memory_total":536870912}}]"#
    )
}

fn wait_for(timeout: Duration, cond: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    cond()
}

fn loads_without_pid(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("loads.log"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.split_once(':').map_or(l, |(_, rest)| rest).to_string())
        .collect()
}

#[test]
fn slow_igpu_loads_cpu_first_caches_skips_vulkan_and_refreshes_policy_on_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("parakeet.gguf");
    fs::write(&model, b"dummy").unwrap();
    let devs = igpu_devices("AMD Radeon 610M");
    write_scripted_engine(
        dir.path(),
        EngineSpec {
            binary_name: PARAKEET_BINARY,
            devices_json: &devs,
            load_kind: "integrated",
            load_name: "AMD Radeon 610M",
            cpu_delay_ms: 10,
            vk_delay_ms: 80,
            vk_falls_back_to_cpu: false,
        },
    );
    let cache_path = dir.path().join(CACHE_FILE);
    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned());
    // Hold a request guard so the probe stays queued while we inspect the
    // serving slot's exact load history (R2-2: zero Vulkan load on serving path).
    {
        let _req = sup.begin_request(PARAKEET_BINARY);
        engine.preload(PreloadSource::Startup).unwrap();
        assert_eq!(
            loads_without_pid(dir.path()),
            ["cpu:None"],
            "serving slot must load CPU directly without touching Vulkan first"
        );
        assert_eq!(
            sup.status(&[PARAKEET_BINARY])[0].backend,
            Some(Backend::Cpu)
        );
    }
    sup.spawn_pending_probe(PARAKEET_BINARY);

    assert!(wait_for(Duration::from_secs(5), || {
        sup.status(&[PARAKEET_BINARY])[0]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("CPU faster than integrated GPU AMD Radeon 610M"))
    }));
    let status = sup.status(&[PARAKEET_BINARY])[0].clone();
    assert_eq!(status.backend, Some(Backend::Cpu));
    assert_eq!(status.preference, Some(BackendPreference::Auto));
    assert!(status.warm);

    // R2-9: switching from cached `auto -> cpu` to explicit `cpu` reuses the
    // CPU process while refreshing `preference` and `reason`.
    let explicit_cpu = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned())
        .with_backend(BackendPreference::Cpu);
    explicit_cpu.preload(PreloadSource::Startup).unwrap();
    let updated = sup.status(&[PARAKEET_BINARY])[0].clone();
    assert_eq!(updated.preference, Some(BackendPreference::Cpu));
    assert_eq!(updated.reason.as_deref(), Some("backend_preference = cpu"));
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
    assert_eq!(loads_without_pid(dir.path()), ["cpu:None"]);
    sup2.shutdown();
}

#[test]
fn fast_igpu_stages_warms_and_promotes_vulkan_off_slot() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("parakeet.gguf");
    fs::write(&model, b"dummy").unwrap();
    let devs = igpu_devices("AMD Radeon 8060S");
    write_scripted_engine(
        dir.path(),
        EngineSpec {
            binary_name: PARAKEET_BINARY,
            devices_json: &devs,
            load_kind: "integrated",
            load_name: "AMD Radeon 8060S",
            cpu_delay_ms: 80,
            vk_delay_ms: 10,
            vk_falls_back_to_cpu: false,
        },
    );
    let cache_path = dir.path().join(CACHE_FILE);
    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned());
    engine.preload(PreloadSource::Startup).unwrap();

    assert!(wait_for(Duration::from_secs(5), || {
        sup.status(&[PARAKEET_BINARY])[0].backend == Some(Backend::Vulkan)
    }));
    let status = sup.status(&[PARAKEET_BINARY])[0].clone();
    assert_eq!(status.device_kind, Some(DeviceKind::Integrated));
    assert!(
        status.warm,
        "staged Vulkan speech engine must arrive already warm"
    );
    assert_eq!(
        ProbeCache::load(&cache_path).entries[0].winner,
        Backend::Vulkan
    );
    sup.shutdown();
}

#[test]
fn discrete_hybrid_and_explicit_vulkan_never_probe_or_pin_cpu() {
    for (label, devices_json, load_kind, load_name, pref) in [
        (
            "discrete",
            discrete_devices("NVIDIA GeForce RTX 4090"),
            "discrete",
            "NVIDIA GeForce RTX 4090",
            BackendPreference::Auto,
        ),
        (
            // R2-6: hybrid host whose discrete GPU transiently failed and landed
            // on the iGPU must NEVER probe or pin the host to CPU.
            "hybrid-fallback",
            hybrid_devices("NVIDIA GeForce RTX 4090", "AMD Radeon 610M"),
            "integrated",
            "AMD Radeon 610M",
            BackendPreference::Auto,
        ),
        (
            "explicit-vulkan",
            igpu_devices("AMD Radeon 610M"),
            "integrated",
            "AMD Radeon 610M",
            BackendPreference::Vulkan,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("parakeet.gguf");
        fs::write(&model, b"dummy").unwrap();
        write_scripted_engine(
            dir.path(),
            EngineSpec {
                binary_name: PARAKEET_BINARY,
                devices_json: &devices_json,
                load_kind,
                load_name,
                cpu_delay_ms: 5,
                vk_delay_ms: 80,
                vk_falls_back_to_cpu: false,
            },
        );
        let cache_path = dir.path().join(CACHE_FILE);
        let sup = Supervisor::new(Settings {
            directory: Some(dir.path().to_path_buf()),
            probe_cache_path: Some(cache_path.clone()),
            ..Settings::default()
        });
        let engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned())
            .with_backend(pref);
        engine.preload(PreloadSource::Startup).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        assert!(!cache_path.exists(), "{label} must never write probe cache");
        assert_eq!(
            sup.status(&[PARAKEET_BINARY])[0].backend,
            Some(Backend::Vulkan),
            "{label} must stay on Vulkan"
        );
        sup.shutdown();
    }
}

#[test]
fn llm_serves_uncached_on_cpu_probes_at_1024_context_and_preserves_concurrent_cache() {
    let dir = tempfile::tempdir().unwrap();
    let parakeet_model = dir.path().join("parakeet.gguf");
    let llm_model = dir.path().join("qwen3.gguf");
    fs::write(&parakeet_model, b"dummy").unwrap();
    fs::write(&llm_model, b"dummy-llm").unwrap();
    let devs = igpu_devices("AMD Radeon 610M");
    for bin in [PARAKEET_BINARY, LLM_BINARY] {
        write_scripted_engine(
            dir.path(),
            EngineSpec {
                binary_name: bin,
                devices_json: &devs,
                load_kind: "integrated",
                load_name: "AMD Radeon 610M",
                cpu_delay_ms: 10,
                vk_delay_ms: 80,
                vk_falls_back_to_cpu: false,
            },
        );
    }
    let cache_path = dir.path().join(CACHE_FILE);
    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let speech = ParakeetEngine::new(sup.clone(), parakeet_model.to_string_lossy().into_owned());
    let llm = LlmEngine::new(
        sup.clone(),
        llm_model.to_string_lossy().into_owned(),
        BackendPreference::Auto,
        Some(4096),
    );
    speech.preload(PreloadSource::Startup).unwrap();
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
    assert_eq!(res.backend, Backend::Cpu);

    assert!(wait_for(Duration::from_secs(5), || {
        ProbeCache::load(&cache_path).entries.len() == 2
    }));
    let loads = loads_without_pid(dir.path());
    assert!(loads.iter().any(|l| l == "auto:1024") && loads.iter().any(|l| l == "cpu:1024"));
    assert!(loads.iter().any(|l| l == "cpu:4096"));
    sup.shutdown();
}

#[test]
fn failed_probe_pins_cpu_without_retrying_on_next_request() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("parakeet.gguf");
    fs::write(&model, b"dummy").unwrap();
    let devs = igpu_devices("AMD Radeon 610M");
    write_scripted_engine(
        dir.path(),
        EngineSpec {
            binary_name: PARAKEET_BINARY,
            devices_json: &devs,
            load_kind: "integrated",
            load_name: "AMD Radeon 610M",
            cpu_delay_ms: 80,
            vk_delay_ms: 5,
            vk_falls_back_to_cpu: true,
        },
    );
    let cache_path = dir.path().join(CACHE_FILE);
    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned());
    engine.preload(PreloadSource::Startup).unwrap();

    assert!(wait_for(Duration::from_secs(5), || {
        sup.status(&[PARAKEET_BINARY])[0]
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("CPU fallback after integrated GPU probe failed"))
    }));
    assert!(!cache_path.exists());

    // R2-4: a second request after terminal probe failure must stay pinned on
    // CPU and never trigger another Vulkan probe load.
    let loads_before = loads_without_pid(dir.path()).len();
    engine.preload(PreloadSource::Startup).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(loads_without_pid(dir.path()).len(), loads_before);
    assert_eq!(
        sup.status(&[PARAKEET_BINARY])[0].backend,
        Some(Backend::Cpu)
    );
    sup.shutdown();
}

#[test]
fn returning_from_explicit_cpu_to_auto_runs_probe_instead_of_stranding() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("parakeet.gguf");
    fs::write(&model, b"dummy").unwrap();
    let devs = igpu_devices("AMD Radeon 8060S");
    write_scripted_engine(
        dir.path(),
        EngineSpec {
            binary_name: PARAKEET_BINARY,
            devices_json: &devs,
            load_kind: "integrated",
            load_name: "AMD Radeon 8060S",
            cpu_delay_ms: 80,
            vk_delay_ms: 10,
            vk_falls_back_to_cpu: false,
        },
    );
    let cache_path = dir.path().join(CACHE_FILE);
    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });
    let cpu_engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned())
        .with_backend(BackendPreference::Cpu);
    cpu_engine.preload(PreloadSource::Startup).unwrap();
    assert!(!cache_path.exists());

    let auto_engine = ParakeetEngine::new(sup.clone(), model.to_string_lossy().into_owned())
        .with_backend(BackendPreference::Auto);
    auto_engine.preload(PreloadSource::Startup).unwrap();
    assert!(wait_for(Duration::from_secs(5), || {
        sup.status(&[PARAKEET_BINARY])[0].backend == Some(Backend::Vulkan)
    }));
    assert_eq!(
        ProbeCache::load(&cache_path).entries[0].winner,
        Backend::Vulkan
    );
    sup.shutdown();
}
