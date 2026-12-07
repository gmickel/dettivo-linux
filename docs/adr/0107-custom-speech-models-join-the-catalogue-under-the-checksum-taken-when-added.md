# 0107. Custom speech models join the catalogue under the checksum taken when they are added

Status: Accepted 2026-12-07

## What this gives you

A whisper.cpp ggml or GGUF speech model the catalogue does not list becomes selectable in `config.toml`, the CLI and Settings / Models with `dettivo speech add <file>`. Catalogue models already in the Hugging Face cache are taken in with `dettivo speech discover --apply` instead of being downloaded again. Downloads can go through a Hugging Face mirror (`[models] mirror_url` or `HF_ENDPOINT`). No path loads a model file that was not checked against a known SHA-256.

## Situation

Every speech model came from the compiled catalogue, pinned by URL and SHA-256 (ADR 0005), and the load gate refuses a catalogue model that has not verified. Someone testing a fine-tune or a newer conversion had to wait for a catalogue release, or point `[models] catalogue_file` at a hand-written catalogue whose entries must name an allowlisted HTTPS source. Someone who had fetched the same whisper.cpp files with Hugging Face tools downloaded them a second time. Someone behind a network that blocks huggingface.co could not download at all, though the checksum alone already decides whether bytes are acceptable.

The catalogue entry, the model directory, the manifest with its recorded file identities, the verifier and the status rows already describe a model end to end. A second registry beside them would have needed its own status, selection, deletion and load paths.

## Decision

- A custom model is a catalogue entry built from `<models>/custom/<provider>/<id>/custom.json`. The daemon appends these entries to the catalogue it serves (`Catalogue::with_custom`) whenever it builds the store or resolves a model path. An entry whose id the catalogue already uses for that provider is skipped. A `#[serde(skip)]` flag on the entry marks it, so no catalogue document can declare one, and `ModelStore::dir` places it under `custom/`.
- `speech.models.add` accepts a provider whose engine reads a single model file: `whisper` (ggml magic `lmgg`) or `parakeet` (`GGUF`, versions 1 to 3). The header is read from the source and again from the placed file. The file is hard-linked in, or copied when the filesystems differ, hashed, and recorded in `custom.json` and a verified `manifest.json`. The source is never modified. A relative path, a wrong header, an id that is taken or malformed, or another provider is `INVALID_PARAMS` naming the reason, and nothing is left behind.
- From then on the existing gate holds the custom model to the checksum taken when it was added. `speech.models.delete` removes the file and the registration. `speech.models.download` refuses the model with `INVALID_PARAMS`. Status rows carry `source = "custom"`, and catalogue rows still carry no `source`.
- `speech.models.discover` considers only missing single-file catalogue models of the speech providers. Candidates are the regular files under the hub (symlinked files resolved once, directory links not followed) whose size is the entry's. A candidate counts only if its SHA-256 is the catalogue's. Without `apply` nothing changes. With `apply` the placed file is the one hashed before it is renamed into place.
- `[models] mirror_url`, when set, replaces `https://huggingface.co/` in the catalogue's sources for downloads. When it is empty the daemon's `HF_ENDPOINT` does. The config key wins because it is the file Dettivo owns; a systemd user service seldom sees a shell's `HF_ENDPOINT`. The download path and its SHA-256 check are unchanged.

## Consequences

- A custom model has no catalogue metadata. Its license reads `unknown`, its languages `multilingual`, and it has no language ranking, so first run never recommends it.
- A hard link shares the source's inode. Editing the source in place changes the model, the recorded size and modification time stop matching, and the next load hashes the file and quarantines it. Deleting the source leaves the model intact.
- Discovery hashes every same-size candidate, about a second per gigabyte on SHA-NI hardware. It runs only when asked, and only for missing models.
- A provider whose engine is not built (a Qwen3-ASR engine, for instance) cannot take custom models until its engine ships. `speech.models.add` then gains it with that engine's header check.
