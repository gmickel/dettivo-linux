# Installing

One command puts Dettivo for Linux on Arch, Omarchy, Debian 13, Ubuntu 26.04 LTS, Fedora or openSUSE Tumbleweed (x86_64, Qt 6.8 or newer), and one more enables it in your session. Nothing here needs a GPU: the engines run on Vulkan when a device is installed and on the CPU otherwise, and models download on first run ([docs/models.md](models.md)).

## From the signed repository

```
# adds Dettivo's signed repository and installs Dettivo, after one yes
curl -fsSL https://raw.githubusercontent.com/gmickel/dettivo-linux/main/install.sh | sh
systemctl --user enable --now dettivod.socket   # the daemon starts on the first request
dettivo setup omarchy                           # on Omarchy; use `dettivo setup hyprland` (or sway / niri) elsewhere
dettivo doctor                                  # what is installed, what is missing, which tier this machine is
```

From then on your system package manager (`pacman -Syu`, `apt upgrade`, `dnf upgrade` or `zypper dup`) updates Dettivo; after an update, `systemctl --user restart dettivod` makes the new version answer. The installer comes from this repository on GitHub, not from the package host, so the bucket's credentials cannot change what you run. It reads `/etc/os-release` and runs on Arch Linux (including Omarchy and Arch derivatives), Debian 13 (trixie), Ubuntu 26.04 LTS (resolute), Fedora (44 and 45) and openSUSE Tumbleweed, on x86_64 with Qt 6.8 or newer. It downloads the repository's key and checks that the file holds Dettivo's release key and nothing else. It checks any existing Dettivo repository configuration and refuses one that points elsewhere or omits signature verification. Then it lists every command it will run with `sudo` and asks once before running them. `--dry-run` fetches and checks the key and prints the plan without changing anything; `--yes` skips the question. It never builds from source. Elsewhere it stops and says why: Debian 12, Ubuntu 24.10 and older and openSUSE Leap ship a Qt older than 6.8, which Dettivo needs; interim Ubuntu releases older than 26.04 LTS are unsupported; NixOS uses the Nix flake; aarch64 comes later ([ADR 0113](adr/0113-releases-publish-a-signed-pacman-repository-at-pkg-dettivo-dev.md)). On Omarchy, `dettivo setup omarchy` offers the same repository when it is not configured yet, and `dettivo setup omarchy --check` reports it.

First fetch `KEY.gpg` and confirm that `gpg --show-keys KEY.gpg` prints one key with the fingerprint `1CFE 6C25 3575 3A58 A33E  B4EF 082E CD68 BFF5 4DDB` before running any privileged command below:

```
curl -fsSLO https://pkg.dettivo.dev/KEY.gpg
gpg --show-keys KEY.gpg
```

### Arch Linux and Omarchy

```
sudo pacman-key --add KEY.gpg
sudo pacman-key --lsign-key 1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB
printf '\n[dettivo]\nSigLevel = Required DatabaseRequired TrustedOnly\nServer = https://pkg.dettivo.dev/arch/$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu dettivo/dettivo-bin
```

### Debian 13 (trixie) and Ubuntu 26.04 LTS (resolute)

Install the verified key into `/usr/share/keyrings/dettivo-archive-keyring.gpg`:

```
gpg --dearmor < KEY.gpg | sudo tee /usr/share/keyrings/dettivo-archive-keyring.gpg >/dev/null
sudo chmod 644 /usr/share/keyrings/dettivo-archive-keyring.gpg
```

On Debian 13 (trixie):

```
sudo tee /etc/apt/sources.list.d/dettivo.sources >/dev/null <<'EOF'
Types: deb
URIs: https://pkg.dettivo.dev/deb/debian-13
Suites: trixie
Components: main
Architectures: amd64
Signed-By: /usr/share/keyrings/dettivo-archive-keyring.gpg
EOF
sudo apt-get update && sudo apt-get install dettivo
```

On Ubuntu 26.04 LTS (resolute):

```
sudo tee /etc/apt/sources.list.d/dettivo.sources >/dev/null <<'EOF'
Types: deb
URIs: https://pkg.dettivo.dev/deb/ubuntu-26.04
Suites: resolute
Components: main
Architectures: amd64
Signed-By: /usr/share/keyrings/dettivo-archive-keyring.gpg
EOF
sudo apt-get update && sudo apt-get install dettivo
```

### Fedora (44, 45)

```
sudo install -Dm644 KEY.gpg /etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
sudo rpm --import /etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
sudo tee /etc/yum.repos.d/dettivo.repo >/dev/null <<'EOF'
[dettivo]
name=Dettivo for Linux
baseurl=https://pkg.dettivo.dev/rpm/fedora/$basearch
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
EOF
sudo dnf --refresh install dettivo
```

### openSUSE Tumbleweed

```
sudo install -Dm644 KEY.gpg /etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
sudo rpm --import /etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
sudo tee /etc/zypp/repos.d/dettivo.repo >/dev/null <<'EOF'
[dettivo]
name=Dettivo for Linux
baseurl=https://pkg.dettivo.dev/rpm/opensuse/$basearch
enabled=1
autorefresh=1
gpgcheck=1
repo_gpgcheck=1
pkg_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
EOF
sudo zypper refresh dettivo && sudo zypper install --from dettivo dettivo
```

When the release key gets a new signing subkey, or its subkey a later expiry, package managers need the updated public key before they accept packages signed with it. Re-run the key step above (or `install.sh`); the trust you gave the fingerprint stays ([docs/RELEASING.md](RELEASING.md#the-signed-package-repository)).

## From a GitHub release, once

```
url="$(curl -s https://api.github.com/repos/gmickel/dettivo-linux/releases/latest | grep -o 'https://[^"]*dettivo-bin-[^"]*x86_64\.pkg\.tar\.zst' | head -1)"
curl -LO "$url" && curl -LO "$url.sha256"             # the package and its checksum
sha256sum --check "${url##*/}.sha256"                # the file CI installed and tested
sudo pacman -U "./${url##*/}"                        # a local file: pacman needs no signature
systemctl --user enable --now dettivod.socket   # the daemon starts on the first request
dettivo setup omarchy                           # the bindings, the bar plugin and the pill on Omarchy
dettivo doctor                                  # what is installed, what is missing, which tier this machine is
```

Every release carries `dettivo-bin-<version>-1-x86_64.pkg.tar.zst` and its `.sha256` beside the tarball. It is the package the rig installed and tested in a clean Arch container before the release went out, and the same file the repository serves. pacman does not update a package installed this way, so install each new release the same way and restart the daemon with `systemctl --user restart dettivod`; adding the repository later turns the next release into an ordinary upgrade of the same package.

The AUR paused new account registration in September 2026 because of automated sign-ups, so Dettivo's publishing account can't be created until it reopens. The recipes, the key and the release job are ready ([ADR 0069](adr/0069-releases-ship-the-pacman-package-until-the-aur-account-exists.md)); `scripts/packaging/aur-status.sh` reports whether registration is open and the names are free.

## From the AUR (once published)

```
yay -S dettivo-bin                              # the release build, ready in a minute
systemctl --user enable --now dettivod.socket   # the daemon starts on the first request
dettivo setup omarchy                           # the bindings, the bar plugin and the pill on Omarchy
dettivo setup hyprland                          # the bindings on plain Hyprland (sway and niri likewise)
dettivo doctor                                  # what is installed, what is missing, which tier this machine is
```

`dettivo-bin` repackages the release tarball published on GitHub and verifies it against the `SHA256SUMS` published beside it. `dettivo` builds the same tree from the tagged source with `just package`, which takes the Rust toolchain, CMake, Qt 6, the Vulkan headers and shaderc and around twenty minutes; both install the same files and the same `dettivo.install` message. The packages depend on Qt 6 (base, declarative, svg, wayland), layer-shell-qt, tomlplusplus, wayland, libxkbcommon, PipeWire and the Vulkan loader; a Vulkan driver for your GPU is optional and turns the engines to the GPU tier ([ADR 0029](adr/0029-nfr-calibration-and-the-benchmark-suite.md)).

The systemd preset enables `dettivod.socket` and `dettivo-osd.service` for sessions created after the install; an existing session runs the `enable --now` line once. On Omarchy the bar plugin hosts the pill and `dettivo-osd.service` exits with a notice, so one pill shows ([docs/osd.md](osd.md)).

## On NixOS, from the Nix flake

```
# builds and installs Dettivo for your user; the flag is only needed while flakes are not enabled
nix --extra-experimental-features 'nix-command flakes' profile add github:gmickel/dettivo-linux
```

Or add it to your system's flake, which also brings and enables the units and installs the Vulkan drivers:

```nix
# flake.nix
inputs.dettivo.url = "github:gmickel/dettivo-linux";

# configuration.nix, with inputs passed in through specialArgs
environment.systemPackages = [ inputs.dettivo.packages.x86_64-linux.default ];
systemd.packages = [ inputs.dettivo.packages.x86_64-linux.default ];
systemd.user.sockets.dettivod.wantedBy = [ "sockets.target" ];              # the daemon starts on the first request
systemd.user.services.dettivo-osd.wantedBy = [ "graphical-session.target" ];  # the pill
hardware.graphics.enable = true;   # the Vulkan driver the engines run on
```

The two `wantedBy` lines enable the units the way the pacman package's preset does, and they follow each upgrade, so nothing points at an old store path. Set up the bindings with `dettivo setup hyprland` (or `sway`, `niri`). A `nix profile` install puts the units under `~/.nix-profile/lib/systemd/user`, outside systemd's search path. Link them into your user unit directory once; the links go through the profile, so they follow each upgrade:

```
mkdir -p ~/.config/systemd/user
ln -sf ~/.nix-profile/lib/systemd/user/dettivod.socket ~/.nix-profile/lib/systemd/user/dettivod.service \
  ~/.nix-profile/lib/systemd/user/dettivo-osd.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now dettivod.socket
```

The flake builds the daemon, the CLI, the engines on Vulkan and the Qt apps from the same pinned sources as the release. It installs the files the pacman package installs, under its store path instead of `/usr`, plus the small wrappers Nix puts in front of the Qt apps. Dettivo itself is not in a binary cache yet, so the first install compiles it on your machine, while every dependency comes from the NixOS cache. The engines use Vulkan when `hardware.graphics.enable` provides a Vulkan driver for your GPU, and run on the CPU when there is none; `dettivo doctor` names the backend each engine loaded. The flake is for NixOS; on another distribution with Nix, the store's Qt and Vulkan loader need the host's graphics drivers through a tool such as nixGL ([ADR 0114](adr/0114-a-nix-flake-builds-dettivo-from-the-pinned-sources.md)).

## Optional NVIDIA diarization

The `dettivo-engines-cuda` recipe under `packaging/aur/` builds a drop-in for the post-meeting speaker pass: both diarization engines built for CUDA, the sherpa-onnx engine with its ONNX Runtime providers and the Nemotron engine with its NeMo-Speech.cpp libraries. It depends on Dettivo, CUDA 13 and cuDNN 9. The default package keeps CPU sherpa-onnx diarization, the Nemotron engine on Vulkan, and Vulkan speech recognition and language models; AMD and Intel machines keep that default.

With the drop-in installed, `[engines.diarize] backend = "auto"` selects CUDA when its prerequisite checks pass and falls back to CPU with the reason when they fail. Later model initialization failures and GPU out-of-memory errors do not trigger this fallback. `cuda` requires a working CUDA provider; `cpu` forces CPU. Settings / Models edits this key. `dettivo doctor` and `dettivo speech engines` name the engine path and the backend of its last load. Removing the drop-in returns subsequent engine starts to the CPU package when no explicit engine-directory override is set. Stop active meetings before replacing engine packages, and restart the daemon afterwards to use the new binaries.

## What lands where

| Path | What |
|---|---|
| `/usr/bin/dettivod`, `dettivo`, `dettivo-mcp`, `dettivo-qa` | The daemon, the command line, the MCP server and the QA runner |
| `/usr/bin/dettivo-app`, `dettivo-osd`, `dettivo-sheet`, `dettivo-insert-target`, `dettivo-bar` | The app, the recording pill, the sheet, the insertion target the QA rig drives and the bar render host the visual QA drives |
| `/usr/lib/dettivo/engines/dettivo-engine-{whisper,parakeet,llm,diarize}` | The three ggml engines with Vulkan and CPU fallback, plus CPU diarization |
| `/usr/lib/dettivo/engines-cuda/` | Optional `dettivo-engines-cuda` diarization engines, their ONNX Runtime provider and NeMo-Speech.cpp libraries; an engine here wins over the default |
| `/usr/lib/dettivo/qml/Dettivo`, `DettivoStyle` | The shared QML module and the control style, with their `qmldir` and `qmltypes` |
| `/usr/share/dettivo/omarchy/` | The Omarchy bar plugin `dettivo setup omarchy` installs into the shell |
| `/usr/lib/systemd/user/dettivod.socket`, `dettivod.service`, `dettivo-osd.service` | The user units; `/usr/lib/systemd/user-preset/90-dettivo.preset` enables them |
| `/usr/share/applications/dettivo.desktop` | The launcher entry with its History and Meetings actions |
| `/usr/share/icons/hicolor/scalable/apps/dettivo.svg` and the 16, 32, 64 and 128 px PNGs | The six-bar mark |
| `/usr/share/bash-completion/completions/dettivo`, `/usr/share/zsh/site-functions/_dettivo`, `/usr/share/fish/vendor_completions.d/dettivo.fish` | Completions generated by `dettivo completions <shell>` from the binary that ships |
| `/usr/share/licenses/dettivo/LICENSE`, `/usr/share/licenses/dettivo-bin/LICENSE`, `/usr/share/doc/dettivo/NOTICE.md` | The licence and every vendored component with its licence |

`packaging/manifest.txt` is this list as the package build and the install test check it; models are never in it.

## How the daemon finds an engine

The daemon looks for `dettivo-engine-<name>` in this order and stops at the first file it finds:

1. `[engines] directory` in `config.toml`, when set ([docs/config.md](config.md)).
2. `/usr/lib/dettivo/engines-cuda`, the optional CUDA diarization drop-in.
3. `/usr/lib/dettivo/engines`, where the package installs the engines (in the Nix package, its own `lib/dettivo/engines`).
4. The directory of the running `dettivod` binary (a development checkout).
5. Every `PATH` entry.

`dettivo speech engines` and `dettivo doctor` report the directory that answered for each engine beside the backend of its last load, so a stray build on `PATH` or a CUDA drop-in is visible rather than guessed at. `DETTIVO_FORCE_CPU=1` keeps every engine on the CPU whichever directory it came from.

## Building the package yourself

```
just package                # dist/dettivo-<version>-linux-x86_64.tar.zst and SHA256SUMS, checked against the manifest
scripts/package.sh --cuda   # the CUDA diarization-only tree and its separate manifest
just package-bin            # the dettivo-bin package from that tarball, with required namcap validation
just package-bin build/dist # stage and package from the same optional destination
just package-source         # the dettivo package from an archive of this tree (the full release build)
just install-test           # unpack the package under build/install-root and run every check
```

`just package` builds every crate in release mode with the three ggml engines on Vulkan and the diarization engine with the sherpa-onnx and ONNX Runtime libraries beside it under `usr/lib/dettivo/engines` ([ADR 0035](adr/0035-sherpa-onnx-diarization-engine-and-the-speaker-pass.md)), installs the Qt binaries and the module through CMake with `/usr` as the prefix, adds the units, the desktop entry, the icons, the completions, the licence and `NOTICE.md`, and refuses a tree that differs from `packaging/manifest.txt`. `DETTIVO_PACKAGE_CPU_ONLY=1` builds the engines without Vulkan on a machine without the headers; it is never a release build. `CMAKE_PREFIX_PATH` pointing at unpacked Vulkan-Headers and SPIRV-Headers installs works where the system headers are absent ([docs/engines.md](engines.md)).

`just install-test` runs [`scripts/packaging/install-test.sh`](../scripts/packaging/install-test.sh) against the built package under a prefix, so it touches nothing outside `build/`: the file list, the desktop entry and the units, `dettivo --version`, the completions loading in bash, zsh and fish, Home rendered from the installed module on the offscreen platform, every engine's help, the CPU-fallback smoke (each engine's command line mode on tiny.en, Parakeet v2 and Qwen3 1.7B under `DETTIVO_FORCE_CPU=1`, every result's backend `cpu`) and one dictation of the fixture through the installed daemon with the mock microphone, timed from the completion event against NFR-2. `build/install-test.json` names every step with its outcome, detail and exit code. CI runs the same script on a clean container after `pacman -U`, which proves the runtime path and the import path the binaries carry; `scripts/packaging/install-test.sh --session <package>` on a fresh virtual machine adds the real units, socket activation under 300 ms, `dettivo setup` and the pill's service ([docs/RELEASING.md](RELEASING.md)).

The recipes live under [`packaging/aur/`](../packaging/aur/); `scripts/packaging/lint.sh` (part of `just lint`) keeps their `pkgver` at `Cargo.toml`'s version, their `.SRCINFO` in step with `makepkg --printsrcinfo`, the two install scripts identical, the desktop entry valid and the changelog section present. `packaging/aur/publish.sh <version>` pushes both recipes to the AUR by hand once the GitHub release exists ([ADR 0034](adr/0034-install-layout-cuda-drop-in-and-release-workflow.md)).
