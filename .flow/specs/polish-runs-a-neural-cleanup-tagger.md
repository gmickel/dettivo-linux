---
id: polish-runs-a-neural-cleanup-tagger
title: Polish runs a neural cleanup tagger and is the default mode
---

# Polish runs a neural cleanup tagger and is the default mode

## Goal

Dictations come back cleaned by default without a language model: Polish (`deterministic_polish`, alias `polish`) runs the published `dettivo-cleanup-v1` tagger (INT8 ONNX, 64.3 MB, MIT) and falls back to its rules whenever the tagger is not there. Origin: Gordon, 2026-12-07, approving the integration plan with four decisions (Hugging Face host and MIT licence, the `model` field values, written forms under `smartPunctuation`, the `[polish] cleanup_model` key).

## Acceptance Criteria

- **R1:** The three modes stay `raw`, `deterministic_polish` (alias `polish`) and `enhanced`; no fourth mode, no IPC method or field removed or renamed, and every existing `config.toml` still loads.
- **R2:** `deterministic_polish` runs the tagger through a new engine process, `dettivo-engine-cleanup`, which alone loads ONNX Runtime; `dettivo-language` and `dettivod` link neither ONNX Runtime nor the tokenizer.
- **R3:** Polish runs its rules, with the same text it produced before, whenever `[polish] cleanup_model` is empty, the model is not downloaded or fails its checksum, the engine binary or `libonnxruntime.so` is missing, the engine fails, is degraded or answers late, or the answer does not cover the take's words.
- **R4:** The Rust decoder is a port of the reference: atomizer, constrained Viterbi with forward-backward posteriors, safety kernel (negations, protected tokens, cue-only negations, confidence gate, all-delete safeguard), pair-punctuation seam head, case, written forms (enabled under `smartPunctuation`) and text rebuild. Committed fixtures reproduce every stage and the text of the 99-case seven-language suite byte for byte, 99/99 passing with 0 serious failures; a local end-to-end test runs the engine on the model bundle with the same result.
- **R5:** The catalogue lists `cleanup/dettivo-cleanup-v1` as three files at pinned revision `414a485` on Hugging Face with exact sizes and SHA-256s, `available = true`.
- **R6:** `[polish] cleanup_model = "dettivo-cleanup-v1"` (empty runs the rules only); the outcome's `model` is `cleanup:dettivo-cleanup-v1` when the tagger ran and `deterministic` when the rules did; the policy hash is unchanged.
- **R7:** `[dictation] mode` defaults to `deterministic_polish`; fixtures (`keys.json`, `print_default.json`), the settings key table, the Qt samples and the docs follow.
- **R8:** An ADR (0110) records the decision; `NOTICE.md` lists the new crates; no public text names a private repository, private path or private spec. `[inferred]`

## Boundaries

- Meetings keep their own Polish path (`meetings_archive` runs the rules); the tagger is for dictation, `polish.test` and `transcripts.transcribe`.
- The model is never downloaded on its own; first run and the Models page are unchanged.
- `transcripts.import` and the MCP `start_dictation` tool keep `raw` as their documented default.

## Decision Context

- `ort` 2.0.0-rc.13 (`load-dynamic`) rather than rc.15: rc.14 and later need Rust 1.92, the local toolchain is 1.91 and the workspace already depends on 1.88 (`whisper-rs-sys`). It requests ONNX Runtime API 17, which the shipped 1.27.1 library serves.
- The engine does not depend on `sherpa-onnx-sys`: that crate builds sherpa-onnx from source and fetches ONNX Runtime headers from `github.com/microsoft/onnxruntime`, which answered 404 on 2026-12-07, so a build-time dependency would make the tagger unbuildable with it. The engine finds `libonnxruntime.so` at run time beside itself, under `../lib/dettivo` or in `/usr/lib/dettivo/engines`.
- Measured on 2026-12-07: the engine plus decoder reproduced all 99 reference texts; the engine's rows differed from the reference runtime's by 0.
- The reference atomizer lost a closing mark glued between a backticked span and the text after it (3 of 699 generated texts); the port keeps it, and keeps doubled spaces inside a protected token.
