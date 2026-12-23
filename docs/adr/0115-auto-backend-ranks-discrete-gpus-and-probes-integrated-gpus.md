# 0115. Auto backend ranks discrete GPUs first and probes integrated GPUs

Status: Accepted 2026-12-23, amends [0004](0004-ggml-family-vulkan.md) and [0049](0049-the-daemon-reports-what-runs-configuration-in-force-verified-models-and-the-backend-it-initialised.md)

## What this gives you

Under `backend = "auto"`, Dettivo picks a discrete GPU ahead of an integrated GPU in every ggml engine, and on integrated-GPU-only machines it measures Vulkan against the CPU once per engine, model, and hardware configuration so display-class iGPUs run on the faster CPU while workstation APUs keep Vulkan acceleration. `dettivo doctor` reports the chosen device, the cached probe timings, and the cache path.

## Situation

`backend::choose` in `dettivo-engine-proto` only tested whether an ICD manifest existed under `/usr/share/vulkan/icd.d`, `/etc/vulkan/icd.d`, or `/run/opengl-driver/share/vulkan/icd.d`, without inspecting device type or performance. `dettivo-engine-llm` ranked discrete GPUs ahead of integrated GPUs, but `dettivo-engine-whisper`, `dettivo-engine-parakeet`, and `dettivo-engine-nemotron` picked device 0 in raw Vulkan enumeration order, and none of the four ever preferred the CPU over a slow integrated GPU.

Measurements on 2026-12-23 showed that integrated Vulkan devices span more than an order of magnitude relative to the host CPU:

- **Ryzen 9 9950X3D2 + Radeon 610M (`ymir`, 2 CU RDNA2, `dettivo transcribe` warm):** CPU beat Vulkan by 2.87x on `parakeet-ultra` (11 s: 252 ms vs 723 ms; 66 s: 1631 ms vs 4196 ms) and by 1.23x on `whisper/large-v3-turbo` (11 s: 5115 ms vs 6298 ms; 66 s: 15574 ms vs 19341 ms).
- **Ryzen 9 7950X3D + Radeon 610M (`thor` with `GGML_VK_VISIBLE_DEVICES=1`, framed protocol warm):** CPU beat the 610M on `parakeet-ultra` (4 s: 151 ms vs 266 ms; 11 s: 426 ms vs 715 ms) and on `llm/qwen3-4b-instruct-2507` (32 raw tokens: 1697 ms vs 2988 ms, because RADV exposes shared system RAM as free Vulkan memory), and tied on `whisper/large-v3-turbo` (4 s: 6148 ms vs 6009 ms; 11 s: 6299 ms vs 6056 ms).
- **Ryzen AI Max+ 395 + Radeon 8060S (`artemis`, 40 CU RDNA 3.5, framed protocol warm):** Vulkan beat CPU by 2.63-3.39x on `parakeet-ultra` (4 s: 44 ms vs 117 ms; 11 s: 82 ms vs 278 ms), 14.6-16.0x on `whisper/large-v3-turbo` (4 s: 347 ms vs 5559 ms; 11 s: 384 ms vs 5603 ms), and 2.18x on `llm/qwen3-4b-instruct-2507` (444 ms vs 967 ms).

A blanket rule mapping every integrated GPU to the CPU would severely regress workstation APUs like the Radeon 8060S; keeping the old ICD-only check leaves display-class Ryzen desktops 1.2-2.9x slower and forces unnecessary 30 s and 90 s Vulkan warm-up passes (ADR 0084, ADR 0098) and Parakeet held-key rounds (ADR 0102). Furthermore, `vulkaninfo` is not installed by default on stock Omarchy (`artemis`), so device discovery cannot shell out to it.

## Decision

1. **Discrete-first device selection in all four ggml engines.** `dettivo-engine-whisper`, `dettivo-engine-parakeet`, `dettivo-engine-llm`, and `dettivo-engine-nemotron` query ggml's own device registry (`ggml_backend_dev_*`) and rank `GGML_BACKEND_DEVICE_TYPE_GPU` (discrete) ahead of `GGML_BACKEND_DEVICE_TYPE_IGPU` (integrated), breaking ties by total device memory (`dettivo_engine_proto::backend::rank_gpus`). Each engine tries the ranked devices in order before failing an explicit `vulkan` load or falling back to CPU under `auto`. Explicit `cpu` and `DETTIVO_FORCE_CPU=1` skip GPU enumeration entirely.
2. **Structured device metadata on `LoadedResult` and engine status.** `LoadedResult` gains optional `device_kind` (`discrete`, `integrated`, `cpu`) and `device_name` fields (`skip_serializing_if = "Option::is_none"`). `speech.engines` and `llm.engine.status` forward them along with optional `backend_preference` and `backend_hint`, and `speech.engines` reports the daemon's resolved `probe_cache_path`.
3. **One-time cached micro-probe on integrated-GPU-only hosts.** When `backend = "auto"`, `DETTIVO_FORCE_CPU=1` is unset, and `dettivo-engine-whisper`, `dettivo-engine-parakeet`, or `dettivo-engine-llm` lands on `device_kind = integrated` without a cached verdict, the supervisor immediately parks the serving slot on CPU (so dictation and polish stay responsive with zero shader-compile delay and no Parakeet held-key rounds) and probes Vulkan against CPU once in a dedicated off-slot engine process:
   - Speech engines run a bundled 4-second public-domain speech clip (`crates/dettivo-speech/assets/probe-4s.ulaw`, expanded in memory, never silence so Whisper runs its decoder). The language engine runs a fixed 32-token raw prompt at temperature 0 and `context_length = 1024`.
   - Vulkan runs one unmeasured warm-up pass at that exact shape before timing the measured pass, avoiding cold shader-compile bias (2.2-2.3x on `artemis`). CPU runs one timed pass. Each pass checks the response's `backend` field so an internal CPU fallback is never credited to Vulkan.
   - Vulkan wins only when `vulkan_ms <= 0.85 * cpu_ms`; ties and slower iGPUs keep CPU so they skip Vulkan warm-up and hold no VRAM. When Vulkan wins and the verdict persists cleanly, the supervisor reloads the serving slot onto Vulkan and runs its normal warm-up.
   - Results persist atomically in `$XDG_CACHE_HOME/dettivo/backend-probe.json` (serialized under a process-local lock with unique temp names), keyed on engine binary name and file identity, model file identity, CPU model, PCI display topology plus `GGML_VK_VISIBLE_DEVICES`, and Vulkan ICD manifests (honoring `VK_DRIVER_FILES` / `VK_ICD_FILENAMES`) plus referenced driver libraries.
   - Probing yields between passes whenever a real dictation or generation request is waiting (`Supervisor::waiting`) and never holds the serving slot lock during probe passes. Cached CPU winners route directly to CPU before touching Vulkan on subsequent loads.
4. **Explicit overrides and `dettivo doctor`.** `backend = "vulkan"`, `backend = "cpu"`, and `DETTIVO_FORCE_CPU=1` never consult or populate the probe cache and retain their ADR 0049 semantics. `dettivo doctor` reads the cache file at the daemon-reported `probe_cache_path`, prints each running engine's device name, device kind, probe verdict, cached probe table, and cache path (removing the file forces a re-probe), and surfaces `backend_hint` only for unprobed engines running on an integrated GPU under `auto` (such as `dettivo-engine-nemotron`).

## Consequences

- Discrete-GPU machines (`thor` RTX 4090) and CPU-only machines pay zero probe overhead and write no cache file.
- Display-class integrated GPUs (`ymir` Radeon 610M) automatically run speech and local LLM on CPU after one ~2-12 s background probe per model, avoiding both slower inference and Vulkan's 30 s / 90 s warm-up passes, and report `tier = cpu` with the probe timings in `tier_reason`.
- Strong integrated GPUs (`artemis` Radeon 8060S) stay on Vulkan with measured confirmation.
- Driver upgrades, model changes, engine upgrades, or adding a discrete GPU change the cache key and trigger a fresh single probe automatically.
- `dettivo-engine-proto` remains free of Vulkan and C library dependencies, and no new IPC contract method is introduced.
