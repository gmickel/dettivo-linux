---
id: auto-backend-probes-integrated-gpus
title: Auto backend ranks discrete GPUs first and probes integrated GPUs
---

# Auto backend ranks discrete GPUs first and probes integrated GPUs

## Goal

Keep `backend = "auto"` fast on every Linux GPU topology without manual `config.toml` tuning: pick a discrete GPU whenever one exists, and on integrated-GPU-only machines measure Vulkan against CPU once per `(engine, model, hardware)` so display-class iGPUs (e.g. Radeon 610M) run on the faster CPU while workstation APUs (e.g. Radeon 8060S) keep Vulkan acceleration. Origin: Gordon, 2026-12-23, following `ymir` (Ryzen 9 9950X3D2 + Radeon 610M) measurements and agreed design recommendations.

## Acceptance Criteria

- **R1:** All four ggml engines (`dettivo-engine-whisper`, `dettivo-engine-parakeet`, `dettivo-engine-llm`, `dettivo-engine-nemotron`) query ggml's own device registry (`ggml_backend_dev_*`, no `vulkaninfo` dependency) and select a discrete `GGML_BACKEND_DEVICE_TYPE_GPU` ahead of any `GGML_BACKEND_DEVICE_TYPE_IGPU`, breaking ties by memory where ggml reports it.
- **R2:** `LoadedResult` carries optional structured device metadata (`device_kind`: `discrete` | `integrated` | `cpu` and `device_name`), omitted when absent so existing protocol fixtures round-trip unchanged. `[inferred]`
- **R3:** Explicit backend preferences (`backend = "vulkan"`, `backend = "cpu"`, and `DETTIVO_FORCE_CPU=1`) keep their exact ADR 0049 semantics: `vulkan` refuses rather than falling back to CPU, `cpu` and `DETTIVO_FORCE_CPU=1` never offload to Vulkan or consult/populate the probe cache (and skip ggml Vulkan device selection; Nemotron also skips ggml registry initialization).
- **R4:** Under `backend = "auto"`, discrete-GPU machines and CPU-only machines never run a probe and incur zero extra load or inference work.
- **R5:** Under `backend = "auto"` on an integrated-GPU-only machine, the daemon supervisor caches a one-time Vulkan-vs-CPU comparison per `(engine_binary, engine_version, model_identity, cpu_model, gpu_device_name, gpu_driver_info)` in `$XDG_CACHE_HOME/dettivo/backend-probe.json` (`paths.cache_dir`).
  - For speech engines (`whisper`, `parakeet`), the probe uses a bundled ~4 s real-speech 16 kHz clip (never silence, so Whisper runs its decoder as well as its encoder).
  - For the language model engine (`llm`), the probe uses a short fixed raw prompt (`max_tokens = 32`, `temperature = 0.0`, `context_length = 1024`).
  - Vulkan runs one unmeasured warm-up pass (at that exact clip length for speech, or the same prompt for `llm`) before timing the measured pass, avoiding cold shader-compile bias (ADR 0084, ADR 0098).
  - Vulkan wins only when its measured wall time is `<= 0.85 * cpu_ms`; otherwise CPU wins (avoiding Vulkan's 30 s / 90 s warm-up and VRAM footprint on ties).
  - A failed Vulkan probe or cache I/O error falls back to CPU safely without failing dictation, rewrites, or startup.
- **R6:** On an uncached integrated-GPU-only machine, preload loads the speech engine on **CPU first** so early dictation is never blocked behind shader compilation, then runs the Vulkan-vs-CPU probe in the background once idle, yielding to any waiting real dictation request (`Supervisor::waiting`, matching ADR 0084). For `llm`, the first automatic load runs on CPU when uncached and triggers a background probe once idle (yielding to real generation requests), or loads directly on the cached winner. Once cached, subsequent loads pick the winning backend directly (skipping Vulkan warm-up and Parakeet held-key rounds when CPU won).
- **R7:** `dettivo doctor` (human and `--json`) and `speech.engines` report each loaded engine's active device kind/name and backend selection reason, including cached probe timings and the probe cache file path under `$XDG_CACHE_HOME/dettivo/`. Engines not yet probed (or `nemotron`, which is outside probe scope) display an explicit hint in `dettivo doctor` when running under `auto` on an integrated GPU. No new IPC contract method is added.
- **R8:** `tier::detect` continues to reflect the chosen execution backend (`cpu` when the probe selected CPU, with the probe reason in `tier_reason`, rather than looking like a crash fallback). `[inferred]`
- **R9:** An ADR (amending ADR 0004 and ADR 0049) and `docs/engines.md` record the discrete-first rule, the iGPU probe, cache invalidation key, and `doctor` output. `[inferred]`

## Boundaries

- `dettivo-engine-cleanup` (CPU-only ONNX Runtime) and `dettivo-engine-diarize` (CPU or optional CUDA drop-in) are unchanged.
- Standalone engine CLI invocations (`dettivo-engine-parakeet --wav ...`) apply discrete-first selection (R1) but do not read or write the daemon's probe cache.
- No new IPC method or CLI subcommand for cache clearing; deleting the cache file shown by `dettivo doctor` forces a fresh probe.
- `dettivo-engine-proto` gains no Vulkan or C library dependencies; device enumeration stays inside each ggml engine binary.

## Decision Context

### Measurements (2026-12-23, `dettivo-bin` 0.6.1 engines, framed protocol)

Measured steady-state warm wall time (mean of passes 2 and 3 after cold pass 1) on a 4 s slice and full 11 s `jfk.wav`, plus 32 raw tokens on `qwen3-4b-instruct-2507` (`temperature = 0`, `context_length = 1024`):

| Machine | Load avg | Engine / Model | Workload | CPU warm | iGPU warm | iGPU / CPU | 0.85× verdict |
|---|---|---|---|---:|---:|---:|---|
| `thor` (7950X3D vs Radeon 610M via `GGML_VK_VISIBLE_DEVICES=1`) | 2.08 → 3.80 | `parakeet-ultra` | 4 s | 150.7 ms | 266.1 ms | 1.77× | CPU |
| `thor` (7950X3D vs Radeon 610M) | 2.08 → 3.80 | `parakeet-ultra` | 11 s | 425.9 ms | 714.6 ms | 1.68× | CPU |
| `thor` (7950X3D vs Radeon 610M) | 2.08 → 3.80 | `whisper large-v3-turbo` | 4 s | 6148 ms | 6009 ms | 0.98× | CPU |
| `thor` (7950X3D vs Radeon 610M) | 2.08 → 3.80 | `whisper large-v3-turbo` | 11 s | 6299 ms | 6056 ms | 0.96× | CPU |
| `thor` (7950X3D vs Radeon 610M) | 2.08 → 3.80 | `llm qwen3-4b` | 32 tok | 1697 ms | 2988 ms | 1.76× | CPU |
| `artemis` (Ryzen AI Max+ 395 vs Radeon 8060S) | 1.49 → 4.59 | `parakeet-ultra` | 4 s | 116.7 ms | 44.4 ms | 0.38× | Vulkan |
| `artemis` (Ryzen AI Max+ 395 vs Radeon 8060S) | 1.49 → 4.59 | `parakeet-ultra` | 11 s | 277.9 ms | 82.0 ms | 0.30× | Vulkan |
| `artemis` (Ryzen AI Max+ 395 vs Radeon 8060S) | 1.49 → 4.59 | `whisper large-v3-turbo` | 4 s | 5559 ms | 347.3 ms | 0.062× | Vulkan |
| `artemis` (Ryzen AI Max+ 395 vs Radeon 8060S) | 1.49 → 4.59 | `whisper large-v3-turbo` | 11 s | 5603 ms | 383.7 ms | 0.068× | Vulkan |
| `artemis` (Ryzen AI Max+ 395 vs Radeon 8060S) | 1.49 → 4.59 | `llm qwen3-4b` | 32 tok | 967 ms | 443.8 ms | 0.46× | Vulkan |

Previously measured by Gordon on `ymir` (Ryzen 9 9950X3D2 + Radeon 610M, `dettivo transcribe`, warm):
- `parakeet-ultra`: 11 s CPU 252 ms vs Vulkan 723 ms (2.87×); 66 s CPU 1631 ms vs Vulkan 4196 ms (2.57×).
- `whisper large-v3-turbo`: 11 s CPU 5115 ms vs Vulkan 6298 ms (1.23×); 66 s CPU 15574 ms vs Vulkan 19341 ms (1.24×).

### Key design takeaways

- **Blanket `integrated -> CPU` rejected:** On `artemis` (Radeon 8060S), Vulkan is 16× faster on Whisper, 3.4× faster on Parakeet, and 2.2× faster on Qwen3-4B.
- **4 s clip tracks 11 s cleanly:** Both Parakeet (1.77× vs 1.68× on 610M; 0.38× vs 0.30× on 8060S) and Whisper (0.98× vs 0.96×; 0.062× vs 0.068×) agree on the winner and ratio.
- **Skipping cold pass 1 is mandatory:** On `artemis`, pass 1 took 101.3 ms vs 44.4 ms warm on Parakeet (2.3×) and 754.9 ms vs 347.3 ms warm on Whisper (2.2×); pass 2 and pass 3 differed by under 1%.
- **No `vulkaninfo` dependency:** `artemis` (Omarchy) does not ship `vulkaninfo` by default; ggml's own `ggml_backend_dev_*` registry works everywhere Vulkan is linked.
- **Bundled probe clip:** Store a ~4 s public-domain speech clip (e.g. 4 s of `jfk.wav` encoded as 8-bit μ-law, ~64 KB, decoded in pure Rust with no new crate) inside `dettivo-speech` so probing needs no downloaded fixtures.
- **LLM included in probe scope:** Confirmed with Gordon (2026-12-23) after `thor` 610M measurements showed RADV exposes shared GTT memory as `memory_free`, so `qwen3-4b` loaded on the Radeon 610M and ran 1.76× slower than CPU while running 2.18× faster than CPU on `artemis`'s 8060S. `dettivo-engine-nemotron` stays discrete-first + `doctor` hint only (opt-in diarization).
