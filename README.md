# Dettivo for Linux

Hold `F9`, talk, let go, and your words land in the window you were typing in. Dettivo is a speech workstation for the Linux desktop. It handles dictation, meeting transcription with speaker names, and a searchable history of everything you said, and it runs every model on your own machine. Audio and text leave the machine only when you point Dettivo at an endpoint yourself.

It is built for Omarchy and Hyprland first. It lives in the Omarchy bar, follows the active theme on every surface, and takes the `F9` chords Omarchy already binds for dictation. It also runs on Sway, Niri and any desktop whose portal offers global shortcuts.

![Home: today's dictations, the engines and the agent connections](docs/design/studio/baselines/home.png)

## What you get

- **Clean prose on CPU, without an LLM (`dettivo-cleanup-v1`).** Polish is the default dictation mode: instead of rewriting with a language model, Dettivo runs a 67 MB open-source (MIT) INT8 ONNX token-level tagger on your CPU in tens of milliseconds. It operates strictly on the recognizer's transcript and cannot generate new words: it removes fillers, openers, stutters and self-corrections (`"um let's ship Tuesday actually no Wednesday at three thirty pm"` → `"Let's ship Wednesday at 3:30 PM."`), restores punctuation and capitals across seven languages (EN, DE, FR, ES, IT, PT, NL), and formats numbers, times, units and addresses in English and German. Its safety kernel keeps negations (`not`, `never`, `nicht`, `kein`; dropping `no`/`nein` only as self-correction cues) and technical tokens (paths, URLs, flags, versions, code identifiers) intact, falling back to deterministic rules until the model is downloaded. Presets adapt automatically per app and per browser website (`[polish] sites`). Raw applies replacements and spoken punctuation while keeping protected tokens intact; Enhanced adds an optional local or trusted-endpoint LLM rewrite ([docs/polish.md](docs/polish.md)).
- **Dictation into your focused window.** Hold `F9` or double-tap to talk hands-free (or toggle with `Super+Ctrl+X` on compositors without release bindings such as Niri). Finish hands-free takes by voice (`stop_phrase`), paste your clipboard verbatim into a dictation (`clipboard_phrase`), auto-send Return in chat apps and terminals (`submit_apps`), and pick your microphone in Settings or with `dettivo audio`. Text lands through the Wayland virtual keyboard (or a paste fallback) into the window that had focus when you pressed the key, refusing insertion if focus moves to another window or copying to the clipboard if the starting window could not be verified ([docs/dictation.md](docs/dictation.md)).
- **Meetings without a bot.** Auto-detect active calls from PipeWire and browser context (`[meetings.auto]`) or start by hand. Your microphone and the call record as two tracks on one clock while you take notes, or dictate into other windows when dictation and meetings use separate providers (for example Parakeet for dictation and Whisper for meetings). At stop Dettivo builds the full transcript, runs speaker diarization when enabled and configured to run automatically with its model ready, and writes a summary, decisions and action items when automatic analysis is enabled and a language model is available; export any meeting to md, txt, srt, vtt or json. A headset drop, daemon crash or reboot leaves a recoverable meeting ([docs/meetings.md](docs/meetings.md)).
- **History and file transcription.** Every dictation and meeting is full-text searchable and exportable; retained dictation audio (30 days by default) lets you re-run takes with another model, and meeting audio stays until deleted by default (`[meetings] keep_audio = false` removes tracks after the automatic speaker pass). `dettivo transcribe <file>` transcribes local audio and video files (Opus and video containers via `ffmpeg`) through the daemon ([docs/history.md](docs/history.md)).
- **Your vocabulary and models.** Teach corrections in one step (`dettivo vocabulary learn`, or **Correct & teach** in History), import lists, or let Dettivo suggest `sounds_like` spellings. Register custom local GGUF/ggml speech models (`dettivo speech add`), reuse already-downloaded Hugging Face cache models (`dettivo speech discover --apply`), or point downloads at a mirror ([docs/models.md](docs/models.md)).
- **Agents can use it.** One command registers Dettivo as an MCP server in Claude Code, Codex, Cursor or Claude Desktop, with twenty tools to search transcripts, insert text, follow live meetings (`get_meeting_segments`) or start a dictation. The `dettivo` CLI speaks `--json`, `dettivo dictation stop --print` pipes straight to scripts, and an optional loopback REST shim is built in ([docs/guides/agents.md](docs/guides/agents.md)).
- **Configuration is a file.** `~/.config/dettivo/config.toml` holds every setting. The app's Settings screen edits the same file and keeps your comments ([docs/config.md](docs/config.md)).

![A meeting after stop: the diarized transcript, the speakers and the analysis](docs/design/studio/baselines/meeting-detail.png)

## Requirements

- An x86_64 Linux machine with Qt 6.8 or newer, running PipeWire. Signed package repositories serve native packages for **Arch Linux** (and Omarchy), **Debian 13** (trixie), **Ubuntu 26.04 LTS** (resolute), **Fedora** and **openSUSE Tumbleweed**, and **NixOS** has a Nix flake; on other distributions you can [build from source](#building-from-source).
- A Wayland session. Hotkeys work out of the box on Hyprland, Sway and Niri, and through the GlobalShortcuts portal on GNOME and KDE.
- A GPU is optional. The engines use Vulkan when a driver is installed and fall back to the CPU with smaller default models. `dettivo doctor` tells you which tier your machine is on.
- Disk for the models you pick. The catalogue downloads them on first run, checks every file against a pinned checksum, and resumes interrupted downloads ([docs/models.md](docs/models.md)).

## Install

On **Arch Linux, Omarchy, Debian 13, Ubuntu 26.04 LTS, Fedora (44/45)** and **openSUSE Tumbleweed** (x86_64):

```bash
# adds the signed repository at pkg.dettivo.dev and installs Dettivo, after one yes
curl -fsSL https://raw.githubusercontent.com/gmickel/dettivo-linux/main/install.sh | sh
systemctl --user enable --now dettivod.socket   # the daemon starts on the first request
dettivo doctor                                  # what is installed, what is missing, which tier this machine is
```

Then configure compositor bindings once: `dettivo setup omarchy` on Omarchy (keys, bar plugin and recording pill), or `dettivo setup hyprland` (or `sway`, `niri`) on plain Wayland compositors and add the include line it prints (Niri uses the toggle chord without release bindings). On GNOME and KDE, hotkeys register through the GlobalShortcuts portal with no setup command needed.

> [!IMPORTANT]
> **Upgrading from 0.5.x?** Fresh installs download the 67 MB neural Polish tagger (`dettivo-cleanup-v1`) automatically with your speech model. Existing installs already have their speech model on disk, so Polish falls back to deterministic rules while the tagger is missing: open **Settings › Polish** and click **Download · 67 MB**, or run `dettivo speech download --provider cleanup --model dettivo-cleanup-v1`. If your `config.toml` explicitly sets `mode = "raw"` (the 0.5.x default), it stays Raw until you switch to **Polish** in Settings › Polish (or run `dettivo config set dictation.mode deterministic_polish`).

From then on your system package manager (`pacman -Syu`, `apt upgrade`, `dnf upgrade` or `zypper dup`) updates Dettivo with the rest of your system. The installer verifies that the repository's key is Dettivo's release key, fingerprint `1CFE 6C25 3575 3A58 A33E  B4EF 082E CD68 BFF5 4DDB`, prints the repository entry and every `sudo` command, and asks once before running them. `--dry-run` fetches and checks the key and prints the plan without changing anything. [docs/install.md](docs/install.md) has the manual steps for every distribution and lists every installed file and the optional CUDA engine for speaker detection on NVIDIA. From `0.6.0` onward, every release on the [Releases page](https://github.com/gmickel/dettivo-linux/releases) carries standalone `.pkg.tar.zst`, `.deb`, `.rpm` packages (each with a `.sha256` file) and the release tarball (`SHA256SUMS`), built natively and tested in clean containers before publication.

On **NixOS** (with flakes enabled):

```bash
nix profile add github:gmickel/dettivo-linux
```

See [docs/install.md](docs/install.md#on-nixos-from-the-nix-flake) for linking the user systemd units after a profile install or adding Dettivo as a NixOS flake input.

**Why not the AUR yet:** Dettivo belongs on the AUR as `dettivo-bin` and `dettivo`, and the recipes and publishing job are ready. In September 2026 the AUR paused new account registration while its team deals with automated sign-ups, so the maintainer account cannot be created yet. The signed pacman repository above brings native `pacman -Syu` updates in the meantime.

### Other distributions

On distributions without a signed repository (any x86_64 Linux with Qt 6.8 or newer, PipeWire and a Wayland session), [build from source](#building-from-source) or use the Nix flake. If you try another distribution, an [issue](https://github.com/gmickel/dettivo-linux/issues) saying what worked helps.

## First run

Open Dettivo from the launcher. When something is missing, three screens walk you through it.

1. **Keys** shows the binding snippet and confirms your key press live.
2. **Models** recommends a speech model for your hardware and downloads it.
3. **Try it** dictates into the screen itself, so you see where the words went and how long it took.

After that, these keys work in every app:

| Key | Does |
|---|---|
| Hold `F9` | Dictate while held; the text lands on release |
| `Super+Ctrl+X` | Start or stop a longer take |
| `Super+Ctrl+Escape` | Cancel the take |
| `Super+Ctrl+Shift+X` | Insert the last transcript again |

`[hotkeys]` in `config.toml` changes any chord. The [user guide](docs/guides/user.md) covers modes, history, meetings, settings and troubleshooting.

## Documentation

| Guide | For |
|---|---|
| [User guide](docs/guides/user.md) | Install, first run, dictate, the modes, history, meetings, settings, and what to do when something fails |
| [Omarchy guide](docs/guides/omarchy.md) | The bar, the panel, `dettivo setup omarchy`, themes, keys and plugin updates |
| [Agent guide](docs/guides/agents.md) | The `dettivo` command tree, `--json` and exit codes, MCP per host, REST and the capability flags |
| [QA guide](docs/guides/qa.md) | The test rig, the packs, visual checks, benchmarks and the release gate, for contributors |

Every topic has its own reference page:

| Page | Covers |
|---|---|
| [docs/dictation.md](docs/dictation.md) | A dictation session, the raw text pipeline, the event stream and `dettivo dictation` |
| [docs/polish.md](docs/polish.md), [docs/polish-models.md](docs/polish-models.md) | The polish layers, per-app presets, the local language model and fine-tunes |
| [docs/insertion.md](docs/insertion.md) | How text reaches the focused window, the fallbacks, and undo |
| [docs/hotkeys.md](docs/hotkeys.md) | Bindings for Hyprland, Sway and Niri, the portal and evdev backends |
| [docs/osd.md](docs/osd.md) | The recording pill, its states and its settings |
| [docs/meetings.md](docs/meetings.md) | Two-stream capture, live transcription, recovery, speakers, notes and analysis |
| [docs/history.md](docs/history.md) | The history store, search, export, re-runs and retained audio |
| [docs/models.md](docs/models.md), [docs/engines.md](docs/engines.md) | The model catalogue and verified downloads; the engine processes and GPU fallback |
| [docs/config.md](docs/config.md) | Every configuration key with its default |
| [docs/daemon.md](docs/daemon.md) | The daemon, its socket, logs and the `dettivo` command |
| [docs/app.md](docs/app.md), [docs/omarchy.md](docs/omarchy.md) | The app's routes, theme sources and desktop entry; the bar widget and panel |
| [docs/mcp.md](docs/mcp.md), [docs/rest.md](docs/rest.md) | MCP for Claude Code, Codex, Cursor and Claude Desktop; the loopback REST shim |
| [docs/install.md](docs/install.md), [docs/RELEASING.md](docs/RELEASING.md) | What the packages install and how a release is gated and published |
| [docs/qa.md](docs/qa.md) | The QA rig: drivers, isolated profiles, the virtual audio rig and the packs |
| [docs/adr/](docs/adr/README.md) | Every architecture decision, why it was made and what it costs |
| [docs/design/](docs/design/README.md) | The design system and the approved visual baselines |

## Building from source

```bash
just build     # every Rust crate and every Qt binary
just test      # Rust unit tests and Qt smoke tests
just lint      # rustfmt, clippy, crate edges, file length, QML lint, docs
just package   # the release tree under dist/ as a tarball
```

You need Rust 1.85 or newer with rustfmt and clippy, CMake, Ninja, a C++20 compiler, Qt 6.8 or newer and `just`. On Arch that is `pacman -S rust cmake ninja qt6-base qt6-declarative qt6-svg qt6-wayland qt6-multimedia jq xorg-server-xvfb just`; `just test` renders each window once on a private Xvfb. The Vulkan engine builds also need `vulkan-headers` and `shaderc`. `just build` names any missing piece and stops before compiling.

The code is a Rust daemon (`crates/dettivod`) that owns one JSON-RPC contract, with every interface as a client of it: the Qt 6 Quick app, pill and bar under `qt/`, the Omarchy plugin under `omarchy/`, the CLI, MCP and REST. Speech recognition (`whisper.cpp` and `parakeet.cpp`), neural cleanup (`dettivo-engine-cleanup` on ONNX Runtime), the language model (`llama.cpp`) and speaker detection (`sherpa-onnx` and `NeMo-Speech.cpp`) run in supervised engine processes, so a crash in native code never takes the daemon down. [STRATEGY.md](STRATEGY.md) sets out the problem and the approach, and [CONTRIBUTING.md](CONTRIBUTING.md) explains how to report a bug. The project doesn't take code contributions.

## Privacy

Dettivo sends no telemetry and makes no network calls you did not configure. Model downloads go only to the hosts the catalogue pins. The language model runs locally unless you trust an endpoint yourself, and the REST shim listens on loopback only, behind a token, and is off by default. Logs never contain transcript text or audio.

## License

Copyright 2026 Gordon Mickel. Dettivo for Linux is free software under the GNU General Public License, version 3 or (at your option) any later version; see [LICENSE](LICENSE). You can use, study, change and share it, and anything you distribute that is built on it must be released under the same licence with its source. [NOTICE.md](NOTICE.md) lists the components the binaries bundle and their licences.
