# Changelog

Every release of Dettivo for Linux is listed here in the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) shape. The release workflow takes the section for the tag's version as the release notes, so a tag without its section fails before anything is built ([docs/RELEASING.md](docs/RELEASING.md)).

## [Unreleased]

## [0.6.2] - 2026-12-24

Automatic backend selection (`backend = "auto"`) now ranks discrete GPUs ahead of integrated GPUs across all four ggml engines and benchmarks Whisper, Parakeet, and local LLM once on integrated-only machines so slow display iGPUs stay on the faster CPU while strong APUs stay on Vulkan.

### Changed

- All four ggml engines (`parakeet`, `whisper`, `llm`, `nemotron`) rank discrete Vulkan GPUs ahead of integrated GPUs (breaking ties by total memory) instead of relying on Vulkan driver enumeration order ([docs/engines.md](docs/engines.md), [ADR 0115](docs/adr/0115-auto-backend-ranks-discrete-gpus-and-probes-integrated-gpus.md)).
- On integrated-GPU-only machines under `backend = "auto"`, `dettivod` loads the serving slot on CPU immediately for `whisper`, `parakeet`, and `llm`, runs a one-time off-slot Vulkan-vs-CPU micro-probe per engine and model, promotes a staged warm Vulkan child when Vulkan beats CPU by at least 15%, and caches the verdict in `$XDG_CACHE_HOME/dettivo/backend-probe.json` keyed by engine binary, model, device, and Vulkan driver fingerprint. `nemotron` stays unprobed and prints a hint in `dettivo doctor` when running on an integrated GPU under `auto` ([docs/engines.md](docs/engines.md), [ADR 0115](docs/adr/0115-auto-backend-ranks-discrete-gpus-and-probes-integrated-gpus.md)).
- `dettivo doctor` shows each engine's device name and class (`discrete`, `integrated`, `cpu`), cached auto-backend probe verdicts and cache path, and a hint when an unprobed engine runs under `auto` on an integrated GPU.

## [0.6.1] - 2026-12-21

Fixes a zombie process leak in `dettivod` when feedback sounds are enabled.

### Fixed

- Reap `pw-play` cue child processes on a background thread started before spawning `pw-play`, preventing `<defunct>` zombie processes from accumulating over long daemon uptimes without blocking the dictation state-transition path.
- Terminate and reap `piper` child processes when writing to Piper's stdin fails during vocabulary sound-alike suggestions, avoiding leaked zombies or hangs on early-exiting or closed-stdin children.

## [0.6.0] - 2026-12-08

Polish runs a local neural cleanup tagger by default, signed repositories bring native updates across Arch, Debian, Ubuntu, Fedora and openSUSE alongside a Nix flake for NixOS, and dictation and meetings gain call auto-detection, file transcription, spoken controls, per-site presets, custom speech models and an enumerated microphone picker.

> **Upgrading from 0.5.x:** Fresh installs fetch the 67 MB `dettivo-cleanup-v1` tagger automatically with your speech model. Existing installs already have their speech model on disk, so Polish falls back to deterministic rules while the tagger is missing: click **Download · 67 MB** in **Settings › Polish** or run `dettivo speech download --provider cleanup --model dettivo-cleanup-v1`. If your `config.toml` explicitly sets `mode = "raw"` (the 0.5.x default), it stays Raw until you switch to **Polish** (or run `dettivo config set dictation.mode deterministic_polish`).

### Added

- Polish runs a cleanup tagger. `dettivo speech download --provider cleanup --model dettivo-cleanup-v1` fetches the 67 MB model once. From the next take on, Polish removes fillers, openers, stutters and self-corrections ("Tuesday, actually no, Wednesday" becomes "Wednesday"), restores punctuation and capitals, in English, German, French, Spanish, Italian, Portuguese and Dutch, and writes out numbers, times, units and addresses spoken in English or German. It runs on the CPU in its own process, `dettivo-engine-cleanup`. It never deletes a negation or a file name, path, URL, address, flag, version or code identifier, and never adds a word. Without the model, or whenever the tagger cannot answer within 3 s, Polish runs its rules as before, and `dettivo polish test` names the model that ran (`cleanup:dettivo-cleanup-v1` or `deterministic`). `[polish] cleanup_model = ""` turns it off ([docs/polish.md](docs/polish.md#the-cleanup-tagger), [ADR 0110](docs/adr/0110-polish-runs-a-neural-cleanup-tagger-and-is-the-default-mode.md)).
- The cleanup model comes with your speech model. Downloading a speech model, in first run, Settings or `dettivo speech download`, also requests the 67 MB cleanup model and the voice gate's model, which with one download at a time (the default) follow it; an empty `[polish] cleanup_model` requests no cleanup model. If your speech model was already on disk, Settings / Polish has one **Cleanup model** row under the dictation mode: its state, a `Download · 67 MB` button while it is missing, `Ready` once it is there, and a switch that turns the tagger off or back on. The mode row's hint now says what each mode does and marks Polish as recommended. `dettivo doctor` gains a `cleanup` line with the fetch command while the model is missing ([docs/polish.md](docs/polish.md#the-cleanup-tagger), [ADR 0111](docs/adr/0111-a-speech-model-brings-the-cleanup-model-and-polish-settings-show-it.md)).
- Signed package repositories at `https://pkg.dettivo.dev/` bring native package-manager updates on Arch Linux (and Omarchy), Debian 13 (trixie), Ubuntu 26.04 LTS (resolute), Fedora and openSUSE Tumbleweed. `curl -fsSL https://raw.githubusercontent.com/gmickel/dettivo-linux/main/install.sh | sh` detects your distribution, verifies the release signing key (`1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB`), prints the repository entry and every `sudo` command before asking once, and configures `pacman`, `apt`, `dnf` or `zypper` so ordinary system updates bring each release. `dettivo setup omarchy` offers the signed pacman repository when it is missing. Standalone `.pkg.tar.zst`, `.deb`, `.rpm` and tarball archives remain on every GitHub Release ([docs/install.md](docs/install.md#from-the-signed-repository), [ADR 0113](docs/adr/0113-releases-publish-a-signed-pacman-repository-at-pkg-dettivo-dev.md)).
- NixOS gets a Nix flake. `nix profile add github:gmickel/dettivo-linux` (with flakes enabled), or the flake as an input of your system, builds the daemon, the CLI, the engines on Vulkan and the Qt apps from the release's pinned sources and installs the files the pacman package installs. Every download is fetched and checked before the build starts. On NixOS the engines find the Vulkan driver under `/run/opengl-driver`. `install.sh` points NixOS users at the flake, and a CI job builds and smoke-tests it nightly, on release tags and on changes to what it builds from ([docs/install.md](docs/install.md#on-nixos-from-the-nix-flake), [ADR 0114](docs/adr/0114-a-nix-flake-builds-dettivo-from-the-pinned-sources.md)).
- Dictate while a meeting records. Starting a dictation during an active meeting runs alongside the meeting capture without interrupting or leaking into the meeting transcript ([docs/meetings.md](docs/meetings.md), [ADR 0106](docs/adr/0106-a-dictation-runs-beside-a-recording-meeting-and-stays-out-of-it.md)).
- Automatic call detection for meetings. Dettivo detects active calls from PipeWire audio streams and browser context, offers or starts recording according to `[meetings.auto] mode` (`off`, `offer`, `auto`) with configurable end grace (`end_grace_seconds`) and per-app rules, and exposes **Call detection** controls under Settings / Meetings ([docs/meetings.md](docs/meetings.md), [ADR 0109](docs/adr/0109-meetings-auto-detect-calls-from-pipewire-and-browser-context.md)).
- `dettivo transcribe <file>` transcribes local audio and video files (including Opus and video containers) through the daemon with configurable `--mode` and `--model` ([docs/dictation.md](docs/dictation.md)).
- Spoken controls and faster vocabulary teaching during dictation: say a stop phrase to end a hands-free take, say a clipboard phrase to paste your current clipboard text verbatim into the dictation, press Return automatically after insertion when configured, and teach new terms in one step ([docs/dictation.md](docs/dictation.md), [ADR 0108](docs/adr/0108-spoken-phrases-teach-and-submit-ease-daily-dictation.md)).
- Per-website Polish presets match the focused browser's URL through bounded AT-SPI inspection so tone and formatting rules adapt per site ([docs/polish.md](docs/polish.md)).
- Custom GGUF/ggml speech models, Hugging Face cache discovery, and download mirrors let you add local speech models under verified checksums or reuse already-cached downloads ([docs/models.md](docs/models.md), [ADR 0107](docs/adr/0107-custom-speech-models-join-the-catalogue-under-the-checksum-taken-when-added.md)).
- Enumerated microphone picker in Settings / General (with a live **Refresh** button and system-default label) and `dettivo audio` CLI commands (`devices`, `set <name>`, `set default`) separate microphones from sink monitors ([docs/config.md](docs/config.md)).
- `dettivo doctor` reports diarization model and engine readiness alongside speech and cleanup providers.

### Changed

- Dictation polishes by default: `[dictation] mode` now defaults to `deterministic_polish`. A file that sets `mode = "raw"` keeps raw dictation, and a request that names a mode gets that mode ([docs/config.md](docs/config.md)).

### Fixed

- The diarization engine builds from a clean checkout again, and the diarization models download again. The ONNX Runtime headers the engine compiles against came from a GitHub repository that now answers 404; they now come from a pinned 9 MB archive and are checked one by one against the same SHA-256s as before. The speaker embeddings were re-uploaded upstream with a changed header, so they now come from a fixed Hugging Face revision holding the original bytes. No checksum changed, and an installed diarization model stays verified ([ADR 0112](docs/adr/0112-the-onnx-runtime-headers-and-speaker-embeddings-come-from-fixed-sources.md)).
- `whisper-rs-sys` builds cleanly with `glslang` 16 on rolling distributions (such as openSUSE Tumbleweed) by guarding duplicate inclusion of `rte.glsl` in Vulkan shaders.
- Settings combo boxes only show hover tooltips when their label is truncated, preventing stray tooltips on short values.

## [0.5.1] - 2026-11-14

The Omarchy bar plugin loads again on Omarchy 4.5.

### Fixed

- The bar widget and panel load on Omarchy 4.5, which loads plugins through `qs:///` URLs. There a plugin folder resolves only the types its `qmldir` lists, so the shell logged `Type DettivoState unavailable` and `DettivoFacts is not a type` and showed no Dettivo widget. The plugin's `qmldir` now declares every component, and the plugin lint fails when a component is missing from it. Run `dettivo setup omarchy` and then `omarchy restart shell` to pick it up; a hot reload keeps the old `qmldir`.

## [0.5.0] - 2026-11-08

Dictation is quicker and more careful in 0.5.0. On a GPU a long Parakeet take's text arrives sooner after you let go, the vocabulary now works with Parakeet and can say how each term tends to be misheard, an empty or noisy take pastes nothing, and dictation keeps working after Hyprland or PipeWire restarts.

### Added

- Double-tap the hold key to dictate hands-free. A tap and then a press within 300 ms lock the take; releasing leaves it recording, the pill shows `locked · press to finish`, and the next press finishes it.
- `[audio] keep_microphone_ready` keeps the microphone open while dictation is idle, so a take starts 450 ms before you press the key and keeps the first word you spoke as it went down. It is off by default because the desktop's microphone indicator stays lit while it is on. The last 10 s live only in the daemon's memory, only the take is written, and the capture closes while the screen is locked and while a meeting records. On Hyprland every locker counts, Omarchy's lock screen included; elsewhere a lock counts when the locker sets logind's `LockedHint`. `dettivo dictation pause` closes it until `dettivo dictation resume` without touching the configuration. `dettivo doctor` and `audio.devices` report whether it is open and which lock signal closes it ([docs/dictation.md](docs/dictation.md#first-and-last-words), [ADR 0092](docs/adr/0092-dictation-can-keep-the-microphone-ready-and-it-is-off-by-default.md)).
- Two dictations into the same field read as one sentence. When a take lands in the window the previous one was typed into, within 30 s and with no typing in between, it starts with one space and keeps its capital only after a sentence end ("I wrote the report" then "And then I left." types " and then I left."). It needs the compositor's input-idle signal (`ext_idle_notifier_v1` version 2); `[dictation] join_continuations = false` turns it off ([docs/insertion.md](docs/insertion.md#consecutive-dictations-join)).
- `[audio] while_dictating = "nothing" | "pause" | "duck" | "mute"` decides what a dictation does to playing media. Duck lowers the default output to 20 % in steps of at most 4 points, about 0.75 s from 80 %, and raises it back after; media changes only once a take has recorded 300 ms, so a tap never touches it, and a volume you set during the take stays. `[hotkeys] pause_media = true` reads as `"pause"` ([docs/dictation.md](docs/dictation.md#media-while-dictating), [ADR 0091](docs/adr/0091-delivery-restores-the-whole-clipboard-joins-continuations-and-ducks-media.md)).
- `dettivo dictation stop --print` finishes the take, prints the processed text on standard output and inserts nothing, so a script or a terminal agent can read a dictation with `text=$(dettivo dictation stop --print)`. It waits up to 60 s for the transcription, exits 6 (`NoSpeech`, new in the CLI exit map) when no speech was heard, and the history records the insertion as `printed` ([docs/dictation.md](docs/dictation.md)).
- `dettivo speech status` and `dettivo doctor` say whether each speech engine is cold, loaded or warm, so you can tell whether the next take pays for a start.
- First run recommends the speech model that transcribes your language best. The Models step reads `[dictation] language`, or your system locale while that is `auto`, and preselects the model the catalogue ranks first for it, with its word error rate beside it. `dettivo speech providers --language de` lists the ranking. The ranks come from a recorded FLEURS run over eight languages, and an existing selection never changes ([docs/models.md](docs/models.md)).
- A vocabulary entry can say how its term tends to be misheard: `{ term = "Clef", sounds_like = ["clay", "cleff"] }` sits beside plain terms in `[dictation] vocabulary`, and Settings / Vocabulary edits the spellings per term. The Enhanced prompt names the spellings with the term, so the rewrite can correct `clay` to `Clef` when the sentence means it. Whisper's prompt still carries the terms only. A vocabulary holds 500 entries, 64 characters a term and 16 spellings a term, and a term repeated in another case is dropped ([docs/dictation.md](docs/dictation.md#vocabulary)).
- Parakeet uses the vocabulary. After decoding a take it weighs each run of heard words that could be a term against the term over the same audio, and writes the term only where the audio supports it. `[dictation] vocabulary_boost` (`off`, `light`, `normal`, `strong`) sets the lean; `normal` is the default. On the benchmark clips, padded as dictation pads a take, `normal` (5.0 nats per token piece) brings back 10 of the 12 terms Parakeet missed, as does `strong` (6.0), and `light` (4.0) 7, with no term written into 25 sound-alike sentences and no change to 7 ordinary ones, for a median of 15 ms added to a take with a candidate on a Vulkan GPU and 1.3 ms at most to one without. A term ending in its own marks, such as `C++`, keeps them once where Parakeet already heard them ([docs/dictation.md](docs/dictation.md#vocabulary)).
- `dettivo vocabulary import <file>` adds a plain-text list to `[dictation] vocabulary` in one command: one term per line, `term = spelling, spelling` for how it is misheard, blank lines and `#` lines skipped. A term already in the vocabulary is skipped and listed, a list that breaks a limit writes nothing and names every line that breaks one, and `--dry-run` shows the change first. The file keeps its comments and entries, and the running daemon uses the new terms on the next take ([docs/dictation.md](docs/dictation.md#importing-a-list)).
- `dettivo vocabulary suggest` proposes `sounds_like` spellings for your terms from what the engine you dictate with actually hears: two Piper voices say each term alone and in a sentence, a term the engine already writes right is reported as needing none, and for the rest the command prints the words the engine wrote instead. `--apply` writes them, adding the spellings to an entry already in `[dictation] vocabulary` in place and adding a named term it lacks; nothing is written without it. On the benchmark clips the generated spellings kept term recall at 13 of 15 for Parakeet and 10 of 15 for Whisper with no false insertion. It needs `piper` and two voices installed locally ([docs/dictation.md](docs/dictation.md#suggesting-sound-alikes)). `dettivo-qa bench vocabulary --vocabulary <file>` measures any vocabulary on the bench clips.
- `dettivo-qa bench vocabulary` measures term recall, false insertions and guard word error rate per engine and model, with the vocabulary off and on, over a synthetic clip set, and for Whisper how many listed names and sound-alikes said alone come back as a term ([docs/qa.md](docs/qa.md#vocabulary-term-recall)).
- `dettivo-qa bench windowed` measures what transcribing in rounds costs in accuracy: it joins FLEURS utterances into 30, 60 and 120 s takes and compares each take's word errors in rounds against one whole transcription, with a paired bootstrap interval per model and language ([docs/qa.md](docs/qa.md#dictation-in-rounds)).

### Changed

- A long Parakeet dictation's text no longer waits for the whole take to be transcribed after you let go. On a GPU the daemon transcribes the take every 1.5 s while you hold the key and, at the release, only about its last 6 s, joined to the rest by word timestamps. On an RTX 4090 a two-minute take shows its text 273 ms after the release instead of 841 ms, a one-minute take 114 ms instead of 525 ms and a 30 s take 88 ms instead of 349 ms, with Parakeet Ultra and v3 as accurate as before on the FLEURS benchmark in English and German. Whisper, the CPU backend and takes under 1.5 s transcribe the whole take as before ([docs/dictation.md](docs/dictation.md#while-you-hold-the-key), [ADR 0102](docs/adr/0102-dictation-decodes-in-rounds-while-the-key-is-held.md)).
- A long dictation's text arrives sooner after you release the key. The speech gate's voice check now listens while you speak, so at the release it has only the last fraction of a second left instead of the whole take. It reaches the same verdict as before. On an RTX 4090 a two-minute Parakeet take's text arrives in 0.89 s instead of 1.27 s, and a one-minute take's in 0.58 s instead of 0.72 s ([ADR 0097](docs/adr/0097-the-speech-check-hears-the-take-while-it-is-captured.md)).
- A take that ends in silence no longer waits out the 200 ms release tail. When the last 150 ms before you let go held no speech by the speech gate's own rules, the take closes at the release and its text is ready about 180 ms sooner; a take released mid-word keeps the whole tail. Typing still waits until 250 ms after the stop, so a short take's typed text gains less than `dettivo dictation stop --print` and the pill do. In one user's History 46 of 52 takes ended that way ([docs/dictation.md](docs/dictation.md#first-and-last-words), [ADR 0093](docs/adr/0093-a-take-runs-from-the-pre-roll-to-the-release-tail-and-a-tap-is-no-take.md)).
- The first dictation after the daemon starts costs what the tenth costs. After every preload the daemon runs 30 s of silence through the engine, so the work a first inference used to pay happens while you speak: in the recorded benchmark the first dictation after daemon start took 330 ms against 296 ms warm on Whisper and 149 ms against 185 ms on Parakeet. The first Whisper dictation after an install or a graphics driver update still compiles the driver's text-decoder shaders, 783 ms against 306 ms warm in the benchmark, once per shader cache; ADR 0084 records it as the accepted exception. The warm-up runs only on a GPU backend. On the CPU the first take already costs what a warm one does, so a CPU-only machine's first dictation never waits behind a warm-up. It is also skipped when the engine recognised within the last minute, and a take never waits for more than a warm-up already running ([ADR 0084](docs/adr/0084-a-loaded-engine-is-warmed-before-the-first-take.md)).
- A take keeps recording for 200 ms after you release the key, so a last word still sounding at the release is in it. `dettivo dictation release` and `stop` answer 200 ms later as a result ([ADR 0093](docs/adr/0093-a-take-runs-from-the-pre-roll-to-the-release-tail-and-a-tap-is-no-take.md)).
- A press released within 300 ms is a tap: it reaches no engine, plays no stop cue, stores nothing, and ends `cancelled` with reason `tap`. A tap on the hold key used to play the stop cue and end with reason `cancelled`.
- Takes shorter than 1.5 s reach the engine padded to 1.5 s, and Parakeet takes carry 400 ms of trailing silence. A padded take that comes back with no text is recognized once more as captured.
- Enhanced keeps the deterministic text when a rewrite comes back at a length no rewrite has: more than twice your words, under 0.4 of them once you dictated more than eight, or your words with one or two meaningful ones taken out, such as a dropped `not`. A local rewrite now stops at 1.5 times the dictation's tokens plus 32 instead of the 1024 tokens `[engines.llm] max_tokens` allows, and falls back at once with `the rewrite ran past its output budget`. On the private eval sets the protected, required and forbidden metrics did not move, and the rule caught Qwen3 1.7B turning `Bitte ändere SettingsView.swift nicht` into its opposite ([docs/polish.md](docs/polish.md#the-length-rules), [ADR 0103](docs/adr/0103-enhanced-rejects-a-rewrite-of-implausible-length-and-stops-at-an-output-budget.md)).
- `[dictation] silence_dbfs` (default -50) replaces `silence_peak_threshold`, which is retired. A file that still sets the old key loads, and the value is ignored ([docs/config.md](docs/config.md)).
- A speech engine on the GPU runs its CPU side on four threads, down from eight, after a measurement showed eight and sixteen gained 3 to 4 ms (2%) on Whisper and nothing on Parakeet.

### Fixed

- An empty or noisy dictation no longer pastes "Thank you." A take now passes a speech gate before the engine hears it. Its loudest 30 ms window must reach -50 dBFS, so a click or keyboard thump stays out, and the Silero model must hear a voice in it, so a fan or music bed stays out too. A gated take shows "Nothing heard" and pastes nothing. The voice check needs `whisper/silero-vad`, which now downloads with any speech model. Without it the level check runs alone, and `dettivo doctor` names the model and `dettivo speech download --model silero-vad` ([docs/dictation.md](docs/dictation.md)).
- Hold to talk survives a lost key release. Hyprland's Lua binds and GNOME can drop the release, which left the take recording until the 300 s limit; now a press 1 s or more into a hold finishes the take, and a key repeat inside that second is ignored. The `dettivo setup` snippets bind the new idempotent verbs `dettivo dictation press` and `release`, which feed one hold-key state machine in the daemon with the portal and evdev paths ([docs/hotkeys.md](docs/hotkeys.md), [ADR 0083](docs/adr/0083-the-hold-key-is-a-daemon-state-machine-and-the-portal-gets-an-app-id.md)). Existing `start` and `stop` bindings keep working.
- Dictation types into the focused window again after Hyprland restarts. The daemon kept the dead instance's `HYPRLAND_INSTANCE_SIGNATURE`, could not verify the focused window, and sent every take to the clipboard ("pinned backend virtual_keyboard is unavailable"), even after a service restart, because the systemd user environment kept the old signature too. The daemon now finds the live instance of its Wayland display under `$XDG_RUNTIME_DIR/hypr/` on every refused connection. The screen-lock watcher, the input-idle watch that joins dictations, and the portal hotkeys reconnect or bind again once the compositor is back. `dettivo doctor` names the instance in use and a stale signature ([docs/insertion.md](docs/insertion.md#after-a-compositor-restart), [ADR 0099](docs/adr/0099-the-live-hyprland-instance-is-found-again-on-every-refused-connection.md), [ADR 0100](docs/adr/0100-every-compositor-connection-comes-back-after-a-compositor-restart.md)).
- Dictation works again after PipeWire restarts. The daemon kept its dead PipeWire connection, so every take recorded nothing and was cancelled as silent until the daemon itself restarted. It now reconnects within a second of PipeWire's return, and a daemon started before PipeWire connects once PipeWire starts. While PipeWire is gone a press fails naming it, and `dettivo doctor` and `audio.devices` say PipeWire is unavailable instead of reporting the always-ready microphone open ([ADR 0092](docs/adr/0092-dictation-can-keep-the-microphone-ready-and-it-is-off-by-default.md)).
- Whisper no longer writes a vocabulary term you did not say. "Omar keeps the spare keys in his desk." had come back as "Omarchy, Hyprland." with the vocabulary on. Each listed term in Whisper's output now has to earn its place: a run of terms that only repeats the list, or a term the model was unsure of, is checked against the same take decoded without the vocabulary, and stays only when that decode heard it too. A listed name said on its own still pastes when the model was sure of it, or when the take decoded without the vocabulary sounds like the name or one of its `sounds_like` spellings ("Hyperland." keeps Hyprland, "Clyde." does not keep Clef). On the benchmark's names said alone that brings back 6 of 10, up from 5, with none of 10 sound-alikes said alone becoming a term. On the benchmark clips Whisper large-v3-turbo keeps all 10 of the 15 terms it wrote before, and writes no term into 25 sound-alike sentences, where it had written 4. The second decode runs only when a term needs it and took about 80 ms on a Vulkan GPU; a take without a listed term comes out exactly as before ([docs/dictation.md](docs/dictation.md#vocabulary), [ADR 0095](docs/adr/0095-a-listed-term-in-whispers-output-earns-its-place.md)).
- A dictation stopped with a chord such as Super+Ctrl+X no longer types shortcuts on Hyprland. The first key waits until 250 ms after the stop, so the chord's modifiers are up before the text goes out ([ADR 0090](docs/adr/0090-the-first-key-waits-a-fixed-250-ms-after-the-stop.md)).
- An image, a file list or rich text on the clipboard is still there after a `clipboard_paste` dictation. Dettivo restored text only; it now snapshots every type the clipboard offers (up to 32 MiB, within 1 s) and offers them all again after `clipboard_restore_delay_ms`, now 500 ms. A copy made during the delay wins over the restore ([docs/insertion.md](docs/insertion.md#the-clipboard-comes-back-whole)).
- The GlobalShortcuts portal opens a session for the daemon on a stock Omarchy install. `dettivo doctor` reported `NotAllowed: An app id is required`; the daemon now registers the app id `dettivo` with the portal before it opens the session, writes `dettivo.desktop` for a source build that has none, and `dettivo doctor` says how the portal identified it. Hyprland's portal, which assigns no keys, is reported as `bound by the compositor`.
- A punctuation word after an article or a determiner such as `my` stays a word in raw dictation. "It took a period of three weeks" had pasted as "It took a. Of three weeks", and "add a dash of salt" lost its dash. The same word as a command ("send me the report period") still ends the sentence, and now only once: Whisper often writes its own full stop after the spoken one, which pasted "Send me the report..". A spoken question mark, exclamation mark or comma beside the one Whisper wrote is also one mark now, so "is it done question mark" no longer pastes "Is it done??", and "report period, then go home" pastes "report. Then go home" instead of "report., then go home" ([docs/dictation.md](docs/dictation.md#the-modes)).
- The first Parakeet dictation longer than 40 s after a GPU driver update or a new Dettivo version no longer stalls for 2.5 to 3.9 s. The engine compiled its GPU kernels for long input only when the first long take needed them; its warm-up after each load now covers every length it runs in one pass, up to 90 s ([ADR 0098](docs/adr/0098-parakeet-warms-up-on-its-longest-single-pass.md)).
- A changed `[hotkeys] hold` takes effect on GNOME and KDE after the daemon reloads its configuration. The desktops kept the first key they saw for a shortcut, so the portal shortcut ids now carry the chord (`dictation-hold-F9`), and a rebind registers a new id.
- A dictation never pastes the vocabulary back when the take was silent, a decoder loop leaves the words before it, and the silence hallucinations and blank markers meetings already dropped (`thanks for watching`, `[BLANK_AUDIO]`) are dropped from dictation too.
- A long vocabulary keeps its first words. The Whisper prompt stops at 500 characters, at a whole word.
- `dettivo dictation stop` on a take with no speech says "no speech was heard" and exits 6, instead of "the session was cancelled (CONFLICT)" with exit 1.
- A list you wrote over several lines in `config.toml` keeps its lines when `dettivo config set` or Settings changes it. An entry that stays keeps the comments above and beside it, and a new entry gets its own line.
- Settings no longer says "The file changed on disk" after its own save. A refusal it showed for a key goes away once the file changes that key.

## [0.4.4] - 2026-10-31

### Fixed

- English dictation stays English when a vocabulary is set. Whisper received `[dictation] vocabulary` as a comma list with no closing punctuation, and that open list turned some English takes into German or Japanese, even with `language = "en"`. The prompt now ends with a full stop, built the same way for dictation, re-runs, retries, meetings and imports ([docs/engines.md](docs/engines.md)). Reported by @DanielKillenberger in #37.

## [0.4.3] - 2026-09-30

### Fixed

- Start meeting starts the next meeting while the last one is still being transcribed, analysed or given its speakers. It used to reopen the finishing meeting, so the next meeting could not start until the last one completed, which took half an hour on the CPU. The finishing meeting shows its progress on its own row and in its meeting view, and its completion leaves the new recording alone. Start meeting still returns to a meeting that is recording or stopping. Reported by @gmickel.
- An engine that moved to the CPU because the GPU was full goes back to the GPU once the GPU has room. It used to stay on the CPU until it had been idle for 5 minutes, so back-to-back meetings transcribed on the CPU for hours. The supervisor now tries the GPU again 2 minutes after the fallback, and doubles the wait up to 30 minutes while the GPU stays full ([ADR 0080](docs/adr/0080-whisper-cpp-carries-a-dtw-median-filter-guard.md)). Reported by @gmickel.
- An engine crash on the GPU logs the Vulkan error that caused it, such as `vk::Device::allocateMemory: ErrorOutOfDeviceMemory`. The crash warning dropped the C++ runtime's `terminate called after throwing an instance of ...` and `what(): ...` lines. Reported by @gmickel.

## [0.4.2] - 2026-09-30

### Fixed

- Dictation works while a game holds the GPU. A Parakeet engine that started with too little GPU memory left failed every dictation with `vk::Device::allocateMemory: ErrorOutOfDeviceMemory` until it was restarted; it now moves to the CPU and finishes the dictation, and any engine that reports the GPU out of memory is restarted on the CPU instead of kept warm ([ADR 0080](docs/adr/0080-whisper-cpp-carries-a-dtw-median-filter-guard.md)). Reported by @gmickel.
- Re-run on a meeting whose transcription failed, was cancelled, stopped or cut short transcribes it again from its retained audio, the same as `dettivo meetings recover <id>`, and the meeting view follows the new run. It was always disabled. When the audio is gone, or the meeting is still recording or being transcribed, Re-run stays disabled and its tooltip says why. Reported by @gmickel.
- The progress bar under a running meeting stage stays inside the processing strip. While it swept, it drew a line from the window's left edge across the sidebar. Reported by @gmickel.

## [0.4.1] - 2026-09-29

### Fixed

- Meetings, imports and re-runs transcribed with Whisper no longer fail on a stretch of audio that crashed the engine. 0.4.0's word timing aborted whisper.cpp when the last part of a chunk lasted about a tenth of a second, which failed a whole meeting at one chunk; the bundled whisper.cpp now skips word timing for such a sliver instead ([ADR 0080](docs/adr/0080-whisper-cpp-carries-a-dtw-median-filter-guard.md)). A meeting that failed this way transcribes when you re-run it.
- A chunk the engine crashes on twice becomes the line `[Not transcribed: speech recognition failed on this part]` and the rest of the transcript is kept, up to three such lines per transcript.
- On meetings longer than a few minutes the speaker pass runs its voiceprint and voice check again. The voice embeddings of the whole meeting went back in one reply too large for the engine to send, and the pass carried on without them ([ADR 0080](docs/adr/0080-whisper-cpp-carries-a-dtw-median-filter-guard.md)).
- Meeting analysis finishes when a game holds the GPU. The language model falls back to the CPU when the GPU has no room for it, a model on the CPU keeps its working memory off the GPU, and `[meetings.analysis] timeout_ms` defaults to 30 minutes, which covers about two hours of meeting on the CPU; on the GPU an hour's analysis still takes about a minute.
- An engine that crashes on the GPU, for instance when a game holds all of the GPU's memory, carries on on the CPU instead of crashing again, and every engine crash logs the engine's last error output.
- Settings saves vocabulary terms and polish transforms again. Adding a term in Settings / Vocabulary, or switching a transform in Settings / Polish, sent no list at all, and the page answered `dictation.vocabulary: expected a list of strings, got null`. Reported by @gmickel.
- `dettivo config set` takes a list or table typed as it appears in the file, such as `dettivo config set dictation.vocabulary '["SapienXT", "Dettivo"]'`. It used to store the brackets inside one entry; the comma form (`SapienXT, Dettivo`) still works. Reported by @gmickel.

## [0.4.0] - 2026-09-28

### Added

- The speaker pass can run NVIDIA Nemotron 3 Diarization: download `diarize/nemotron-3-diarization` and set `[meetings.diarization] model = "nemotron-3-diarization"`. It runs through the new `dettivo-engine-nemotron` on the GPU with Vulkan (or CUDA with the drop-in) and on the CPU otherwise, and diarizes an hour of meeting in about 15 seconds on an RTX 4090 through Vulkan. A meeting that expects more than eight speakers, or a machine without the model, runs the current engine instead and says why in the meeting's `diarization.fallback_reason`. The current engine stays the default: on the final bench the two tie on held-out AMI and German meetings, and the current engine labels English calls with several remote voices better ([ADR 0073](docs/adr/0073-nemotron-3-diarization-runs-through-nemo-speech-cpp.md), [ADR 0078](docs/adr/0078-the-final-bench-keeps-the-sherpa-onnx-set-the-default.md)).
- `[engines.diarize] backend` accepts `vulkan`, and Settings / Models offers it.

### Changed

- Meetings give almost every remote line a speaker. Each sentence takes the speaker who holds most of it, and a line with no diarized speech takes the nearest speaker within 10 seconds. On the final bench about 1 remote line in 300 is left without a speaker, where it was about 1 in 5. A line whose sentences belong to two speakers becomes two lines. `[meetings.diarization]` gains `pause_ms` and `nearest_turn_ms`. `min_coverage` is retired: a file that still sets it keeps loading, and the value is ignored. `min_speaker_share` now applies per sentence and defaults to 0.

- Meetings, imports and re-runs transcribed with Whisper store every word with its start, end and confidence, and each line's start and end follow its words instead of Whisper's segment timestamps, which drift by seconds in long recordings. The speaker pass gets 1.4 points fewer AMI words wrong with the current diarization engine and 2.2 with Nemotron. Named lines with the wrong speaker stay where they were. `[meetings.diarization] pause_ms` defaults to 500.

- Meetings recorded with a system track use both tracks to name speakers. The speaker pass drops a microphone line you barely voiced, which is the other side heard through your microphone or words Whisper heard in silence. On the retained meetings that cut the time "You" lines spent on remote-only speech from 38% to 22%. A call with one remote voice gets that voice on every remote line. A silent system track means several people shared your microphone, so it is diarized like room audio. The pass also learns your voice from your microphone and names a remote line in your voice You. The voiceprint stays on this machine in `<data_dir>/voiceprint.json`. `[meetings.diarization]` gains `bleed_min_voiced`, `single_remote`, `shared_mic`, `voiceprint` (set it to `false` to opt out) and `voice_match`.

- The speaker pass checks each sentence against the voices of the speakers it found, and moves a sentence that clearly sounds like another speaker to that speaker. On AMI meetings that cuts the words under the wrong speaker from 21.1% to 18.6% with the current engine and from 12.5% to 12.0% with Nemotron, for about 25 seconds per meeting hour on the CPU. `[meetings.diarization] voice_check = false` turns it off ([ADR 0076](docs/adr/0076-each-sentence-is-checked-against-the-speakers-voices.md)).

### Fixed

- Piping the CLI into a command that stops reading early, such as `dettivo meetings segments <id> | head`, ends it quietly instead of with a Rust panic.
- A recording's take list (`takes.json`) is written through a temporary file and renamed into place, so a crash during the write can no longer leave recovery an empty list.
- A packaged daemon reports its commit as `build` in `system.version` and `dettivo doctor` instead of `dev`. Reported by @gmickel.
- The install commands download the release package and its checksum and install the local file. pacman refused the direct URL because it asks for a signature the releases do not publish. Reported by @gmickel.
- Dettivo opens while a game or another program holds all of the GPU's memory. The app, the recording pill and every other Dettivo window used to abort with no message when the GPU could not draw them; each now logs one warning and restarts once on Qt's software renderer. `[app] renderer = "software"` draws on the CPU from the start, and `dettivo app status` and `dettivo doctor` report the renderer and why ([ADR 0077](docs/adr/0077-a-window-the-gpu-cannot-draw-restarts-once-on-the-software-renderer.md)). Reported by @gmickel.

## [0.3.0] - 2026-09-26

Agents can follow a running meeting from its first word, even when they start late.

### Added

- Agents can read a running meeting's transcript so far through `meetings.segments`, so a live copilot that attaches late still sees the whole meeting. The same answer is available from `dettivo meetings segments <id>`, the MCP tool `get_meeting_segments` and `/v1/meetings/segments`. A cursor returns only new lines on the next call and keeps working through Stop until the stored transcript is complete. Every line carries its side (`you` or `remote`), and the provisional tail comes back flagged. `docs/guides/agents.md` has a live meeting copilot recipe.

### Changed

- `dettivo meetings segments <id>` prints the transcript so far during a recording instead of "no segments yet". Each line shows its side, and a `~` column marks provisional lines. `--json` prints the whole answer (segments, provisional tail, cursor) instead of the bare segment list. `--follow` started mid-meeting prints the backlog first, then streams without a gap or a duplicate.

## [0.2.0] - 2026-09-25

The first public release of Dettivo for Linux, now open source under GPL-3.0-or-later.

### Added

- Every release carries the `dettivo-bin` pacman package and its checksum, so Arch and Omarchy users can `pacman -U` it from GitHub while the AUR packages wait for AUR account registration to reopen.
- Parakeet Ultra, Moondream's retrained Parakeet TDT 0.6B v3, is available to download beside v2 and v3: the same size and languages, with lower word error on Moondream's benchmarks.
- Home and the meetings list offer Return to meeting while a recording or its final transcription is running.
- Every release publishes the Omarchy plugin to `gmickel/omarchy-dettivo` for `omarchy plugin add`, and will publish `dettivo-bin` and `dettivo` to the AUR once AUR publishing is switched on.
- Meeting titles can be renamed by clicking the title or pressing `t`; Enter saves and Escape cancels.

### Changed

- Dettivo for Linux is now licensed under GPL-3.0-or-later instead of MIT.
- The speech engines compile for one x86-64 baseline (AVX2, FMA, F16C), so the release package runs on any x86-64 CPU from 2013 on rather than only on CPUs like the build machine's.

### Fixed

- Meetings continue on the CPU when an automatic Whisper model load crashes the GPU engine.
- Recognition windows default to 30 seconds with quiet edges trimmed, so automatic language detection follows a language change inside a meeting or import.
- Quiet speech moves the recording bars; both pills use the same logarithmic level curve.
- Automatic meeting titles use the local time zone at the meeting's start.
- Whisper meeting models can be selected while Parakeet remains the dictation provider. Reported by @gmickel.
- Live meetings retain every provisional fragment, acknowledge Stop immediately, and show pending, running, completed and failed processing stages. Unassigned speaker segments remain visible. Reported by @gmickel.
- The Omarchy meeting timer advances through silence, restores its start time on reconnect, and ignores completion events from an older meeting. Reported by @gmickel.
- Long-meeting analysis splits inputs and summary groups that exceed model limits, preserves extracted decisions and actions, and respects cancellation. Reported by @gmickel.
- Omarchy shortcut setup loads the Lua bindings and checks activation before onboarding advances. Missing includes and setup failures can be retried. Reported by @gmickel.
- The Omarchy plugin ships its shared-state registration, loads its panel style without a session environment override, and keeps the idle waveform visible. Reported by @gmickel.
- The bar panel uses an inset, equal-width mode selector and flat themed action buttons.

## [0.1.0] - 2026-09-14

The first release: the native Omarchy port of the Dettivo speech workstation.

### Added

- The Rust daemon behind a socket-activated systemd user unit, the macOS IPC v1 contract with the Linux deltas, and the `dettivo` command line, MCP server and QA runner.
- Dictation into any window through the Wayland virtual keyboard with portal, uinput and clipboard fallbacks; compositor hotkeys on Hyprland, sway and niri.
- Whisper, Parakeet and a local language model as supervised ggml engine processes with the Vulkan backend and a CPU fallback; the shared model catalogue.
- The Qt Quick app, the recording pill and the Omarchy bar plugin on one QML module that resolves every value from the Omarchy theme.
- Meetings, imports, the SQLite history with full-text search, the Polish text layers and the Enhanced pass.
- The `dettivo-bin` and `dettivo` AUR recipes, the release workflow and the clean-machine install test.

### Fixed

- Release packages include the current shared controls, Omarchy meeting helpers and light icon; removed meeting components no longer remain in the package manifest.
- Release checks record a confirmed disabled primary CI workflow as an external prerequisite while preserving failed runs and unexplained missing evidence.

- Home starts meetings through disclosure and displays dictation failures. Model, configuration, REST and configured-host summaries follow their live state.
- Hidden actions and locked settings expose the correct accessibility state. Narrow settings and shorter first-run windows keep controls reachable.
- Dialogs use the shared style without replacing its drawing delegates. History waveform previews defer media initialization until playback and preserve a seek made before the first play.
- Desktop QA isolates host configuration paths, preserves text selection and Return on the private desktop, and checks complete accessibility snapshots.
- Native QML modules install under the private library directory. Package selection excludes debug archives, and failed namcap or incomplete install checks block packaging.
- Reviewed visual baselines and native keyboard verification cover all eighteen surfaces; shortcut handling preserves the hint sheet and the intended modifiers.
