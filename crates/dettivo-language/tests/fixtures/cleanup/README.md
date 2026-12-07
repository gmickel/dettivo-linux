# Cleanup tagger parity fixtures

These files hold the decoder to the reference implementation the tagger was trained and exported with (ADR 0110). `tests/cleanup_parity.rs` reads them.

- `cases.json`: the 99 safety and cleanup cases in English, German, French, Spanish, Italian, Portuguese and Dutch, each with its pass criteria (`expected_exact`, `must_contain`, `must_not_contain`, `serious_if_failed`), the reference's atoms, token ids, action path, keep mask, punctuation, case and written-form tags, and the text the reference decoded. The reference scores 99 of 99 with no serious failure.
- `rows.f32`: the tagger's rows for those cases as ONNX Runtime 1.27.0 computed them from `dettivo-cleanup-v1`, 158 little-endian `f32` values per atom (`rows_offset` in `cases.json` counts values).
- `atoms.json`: 696 texts (the case inputs and generated edge cases) with the reference's atoms. Three generated texts where the reference dropped a closing mark between a backticked span and text glued to it are left out; this atomizer keeps that mark (`atoms.rs`).
- `runtime_config.json`: the model's runtime config, byte-identical to the catalogue file (SHA-256 `889551df1f17124db0515b0be1a6c73fa6d6fc6cc174eb001764e5b8d18c3ac7`).
