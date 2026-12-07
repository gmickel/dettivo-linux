# 0112. The ONNX Runtime headers and speaker embeddings come from fixed sources

Status: Accepted 2026-12-07, amends 0105

## What this gives you

The diarization engine builds from a clean checkout again, and the diarization models download and verify again, with every byte checked against the same SHA-256 pins as before. The headers come from a checksum-pinned archive, so a replaced upload fails the build loudly instead of changing it, and the embeddings from a revision-pinned URL, whose content cannot change.

## Situation

Two upstream changes broke the CI gate, the smoke job and every clean build of `dettivo-engine-diarize`:

- **The headers.** `sherpa-onnx-sys` builds sherpa-onnx's C API against five ONNX Runtime 1.27.1 headers it downloaded from `raw.githubusercontent.com/microsoft/onnxruntime/v1.27.1/...` and checked one by one (ADR 0105). On 2026-12-07 every URL under `github.com/microsoft/onnxruntime`, the API included, answers 404, so the headers cannot be fetched from there.
- **The embeddings.** The two ERes2Net speaker embeddings, `3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx` and `3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx`, are release assets of `k2-fsa/sherpa-onnx` under the `speaker-recongition-models` tag. Both were re-uploaded on 2026-11-19 and are one byte longer, so they fail the catalogue's pins (`c4947caf...` against `c5915837...` for English). Parsed with `onnx`, the English model's 516 nodes, 191 weight tensors, inputs, outputs and metadata are identical; only `producer_version` changed, from `2.4.1` to `2.14.1`.

Three sources hold the same five headers. Microsoft's `Microsoft.ML.OnnxRuntime` 1.27.1 NuGet package does (135 MB, with Windows line endings), and so does `csukuangfj/onnxruntime-libs` release `v1.27.1`, the ONNX Runtime builds sherpa-onnx's own CMake downloads (`onnxruntime-linux-x64-glibc2_17-Release-1.27.1.zip`, 9 MB, byte-identical). The sherpa-onnx release archive the build already pins carries only sherpa's own headers.

For the embeddings, re-pinning to the new bytes would leave the build exposed to the next re-upload. The k2-fsa maintainer's Hugging Face repository `csukuangfj/speaker-embedding-models` serves both original files, with the pinned sizes and SHA-256s, at revision `0743f301363dec56491a490f6d6cbc9d67f9a3bf` (2024-10-14). A revision is immutable.

## Decision

- **Headers from the pinned zip.** `source_build.rs` fetches the 9 MB `onnxruntime-libs` zip under its own SHA-256 (`3b49aa3c...`), unpacks only the five headers with bsdtar, and checks each against its existing pin before the build uses it. The header pins are unchanged. The zip lands in `DETTIVO_SOURCE_CACHE` by its checksum like every other source. The build verifies and unpacks its own copy of the zip in its own directory. A copy under its upstream name in `SHERPA_ONNX_ARCHIVE_DIR` seeds it, and that directory is only read, so a read-only directory or one that CPU and CUDA builds share works; an unreadable or wrong file there counts as a miss, which the cache or the download fills. `scripts/check-toolchain.sh` names bsdtar (libarchive, which pacman itself depends on).
- **Embeddings from the fixed revision.** The catalogue and `scripts/models/fetch-diarization-model.sh` download both embeddings from `https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301.../<file>`. The size and SHA-256 pins are unchanged, so an installed model stays verified and nothing is fetched again.
- **No pin is relaxed.** A file that does not hash to its pin still fails the build or the download, as before.

## Consequences

- A clean build of `sherpa-onnx-sys` downloads 9 MB for the headers instead of five small files. With `DETTIVO_SOURCE_CACHE` set, it downloads it once.
- The engine runs on the exact embedding bytes its calibration and the diarization reports used, so no measured result changes.
- The headers' source is a third party's ONNX Runtime build, used for its headers only. The pins hold it to the release's text, and the NuGet package cross-checks it. ONNX Runtime's binaries still come from the verified sherpa-onnx release archive.
- ADR 0105's twelve build downloads become eight: the seven archives and this zip, all from github.com, about 75 MB in all. The two embeddings are model downloads, outside that count.
