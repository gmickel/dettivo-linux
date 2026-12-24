//! Regression coverage for transient `devices` query failures in
//! `plan_auto_igpu`: warm reuse of an already-loaded model must not repeat the
//! failing `devices` RPC on every request, while a subsequent load change must
//! retry and recover integrated-GPU parking and probing.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dettivo_engine_proto::Backend;
use dettivo_speech::probe_cache::{CACHE_FILE, ProbeCache};
use dettivo_speech::supervisor::{PARAKEET_BINARY, ParakeetEngine, Settings, Supervisor};
use dettivo_speech::{PreloadSource, SttEngine};

fn write_flaky_devices_engine(dir: &Path) -> PathBuf {
    let script = r#"#!/usr/bin/env python3
import json, os, struct, sys, time

DIR = os.path.dirname(os.path.abspath(__file__))
DEV_LOG = os.path.join(DIR, "devices.log")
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
        prior = len(open(DEV_LOG).readlines()) if os.path.exists(DEV_LOG) else 0
        with open(DEV_LOG, "a") as log:
            log.write(f"{PID}\n")
        if prior == 0:
            write_frame({
                "v": 1, "id": fid, "kind": "response", "name": "error",
                "payload": {"request_id": fid, "code": "internal", "message": "transient devices error"}
            })
        else:
            write_frame({
                "v": 1, "id": fid, "kind": "response", "name": "devices",
                "payload": {"devices": [{"kind": "integrated", "name": "AMD Radeon 610M", "memory_total": 536870912}]}
            })
    elif name == "load":
        pref = f["payload"].get("backend_preference", "auto")
        model = f["payload"]["model"]
        if pref == "cpu":
            backend = "cpu"
            payload = {"model": model, "backend": "cpu", "reason": "cpu", "device_kind": "cpu"}
        else:
            backend = "vulkan"
            payload = {
                "model": model, "backend": "vulkan",
                "reason": "vulkan (AMD Radeon 610M)",
                "device_kind": "integrated", "device_name": "AMD Radeon 610M",
            }
        write_frame({"v": 1, "id": fid, "kind": "response", "name": "load", "payload": payload})
    elif name == "recognize":
        time.sleep(0.01 if backend == "cpu" else 0.08)
        write_frame({
            "v": 1, "id": fid, "kind": "response", "name": "recognize",
            "payload": {"text": "ok", "language": "en", "segments": [], "duration_ms": 4000, "backend": backend}
        })
    elif name == "unload":
        write_frame({"v": 1, "id": fid, "kind": "response", "name": "unload", "payload": {}})
"#;
    let path = dir.join(PARAKEET_BINARY);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn device_query_count(dir: &Path) -> usize {
    fs::read_to_string(dir.join("devices.log"))
        .unwrap_or_default()
        .lines()
        .count()
}

#[test]
fn transient_devices_error_skips_warm_reuse_and_retries_on_model_change() {
    let dir = tempfile::tempdir().unwrap();
    let model_a = dir.path().join("parakeet-a.gguf");
    let model_b = dir.path().join("parakeet-b.gguf");
    fs::write(&model_a, b"model-a").unwrap();
    fs::write(&model_b, b"model-b").unwrap();
    write_flaky_devices_engine(dir.path());

    let cache_path = dir.path().join(CACHE_FILE);
    let sup = Supervisor::new(Settings {
        directory: Some(dir.path().to_path_buf()),
        probe_cache_path: Some(cache_path.clone()),
        ..Settings::default()
    });

    // First load: `devices` returns a transient error -> falls back to default load
    // without caching an empty inventory.
    let eng_a = ParakeetEngine::new(sup.clone(), model_a.to_string_lossy().into_owned());
    eng_a.preload(PreloadSource::Startup).unwrap();
    assert_eq!(device_query_count(dir.path()), 1);

    // Identical warm reuse must not send another `devices` RPC.
    eng_a.preload(PreloadSource::Startup).unwrap();
    assert_eq!(
        device_query_count(dir.path()),
        1,
        "warm reuse must not repeat a failing devices query"
    );

    // Switching to another model retries `devices`, discovers the integrated GPU,
    // parks on CPU, and completes the probe.
    let eng_b = ParakeetEngine::new(sup.clone(), model_b.to_string_lossy().into_owned());
    eng_b.preload(PreloadSource::Startup).unwrap();
    assert!(
        device_query_count(dir.path()) >= 2,
        "model change must retry devices query"
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if ProbeCache::load(&cache_path)
            .entries
            .iter()
            .any(|e| e.winner == Backend::Cpu)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        ProbeCache::load(&cache_path)
            .entries
            .first()
            .map(|e| e.winner),
        Some(Backend::Cpu)
    );
    assert_eq!(
        sup.status(&[PARAKEET_BINARY])[0].backend,
        Some(Backend::Cpu)
    );
    sup.shutdown();
}
