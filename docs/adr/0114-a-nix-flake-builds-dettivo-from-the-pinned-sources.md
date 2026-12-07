# 0114. A Nix flake builds Dettivo from the pinned sources

Status: Accepted 2026-12-07

## What this gives you

NixOS users install Dettivo with `nix profile add github:gmickel/dettivo-linux` (with flakes enabled), or as an input of their system flake. The flake builds the daemon, the CLI, the engines on Vulkan and the Qt apps from the same pinned sources as the release, and installs the files the pacman package installs. A nightly job and every release tag prove that it still builds.

## Situation

`install.sh` refused NixOS, and the repository offered nothing a Nix user could install. Three things stood between the release build and a Nix build:

- **No network inside the build.** A Nix build has no network. The three `-sys` build scripts download eight pinned archives: parakeet.cpp, NeMo-Speech.cpp, two ggml trees, sentencepiece, the sherpa-onnx release and source, and the ONNX Runtime header archive. sherpa-onnx's own CMake downloads seven more when it configures: kaldi-native-fbank, kissfft, kaldi-decoder, kaldifst, openfst, eigen and json. It also reads simple-sentencepiece and hclust-cpp from the same place when they are there. Every one of these is pinned by SHA-256, but only fetched at build time.
- **`/usr` paths in the release build.** `scripts/package.sh` installs under `/usr` and checks that layout against `packaging/manifest.txt`. The daemon looks for engines in `/usr/lib/dettivo/engines`.
- **NixOS keeps its Vulkan drivers elsewhere.** It links them under `/run/opengl-driver/share/vulkan/icd.d`. The daemon and the engines looked for a Vulkan driver only in `/usr/share/vulkan/icd.d` and `/etc/vulkan/icd.d`, so on NixOS they would have run on the CPU with a working GPU.

## Decision

The repository root carries `flake.nix` and `flake.lock`, with the package in `nix/package.nix`.

**Toolchain.** nixpkgs is pinned to `nixos-26.11`, which has Qt 6.12, above the 6.8 floor of ADR 0013, and Rust 1.99. The flake builds for `x86_64-linux` only.

**Pinned downloads.** `nix/sources.json` lists every download with its URL and SHA-256. Nix fetches each one as a fixed-output derivation before the build:

- The eight `-sys` archives become `DETTIVO_SOURCE_CACHE`, a directory of links named by checksum. The build scripts already copy from there before they would reach for the network.
- sherpa-onnx's nine archives go into `~/Downloads` under the build's own `HOME`. That is the first place sherpa-onnx's CMake looks.

`scripts/packaging/check-nix-sources.sh`, part of the packaging lint, holds the list and the Rust constants in step both ways. Every checksum a CPU build verifies must be listed under its crate, and every listed checksum must still be pinned. sherpa-onnx's CMake pins change only with the sherpa-onnx source pin. When they drift, the offline Nix build fails with sherpa-onnx's own error.

**The build.** `nix/package.nix` repeats the steps of `scripts/package.sh` rather than calling it, because that script hardcodes the `/usr` prefix:

- Each ggml engine builds in its own `cargo build --features vulkan` (ADR 0079), then the rest of the workspace builds.
- The build sets `DETTIVO_PACKAGE=1`, so the engines carry `$ORIGIN` run paths and no build directory.
- The Qt apps and the QML module go through CMake with `$out` as the prefix. Their import path and run paths therefore point into the store.

**Parity with the pacman package.** The install ends by running `check-manifest.sh` over a `usr/` view of `$out`. The flake ships the files `packaging/manifest.txt` lists, and a file added to the release but not to the flake fails the Nix build. The check runs before the fixup phase, so the only files beyond the manifest are the hidden `.<app>-wrapped` binaries Qt's wrapper adds for the five Qt apps.

**Finding the engines.** `DETTIVO_ENGINE_DIR`, set at build time, takes the place of `/usr/lib/dettivo/engines` in the daemon's engine search. The flake points it at `$out/lib/dettivo/engines`. No wrapper sits in front of `dettivod` or `dettivo`, so the systemd units and the desktop portal see the real binaries. Only the five Qt apps get Qt's wrapper. The user units' `/usr/bin` paths are rewritten to the store.

**Vulkan on NixOS.** One list of driver directories in `dettivo-engine-proto` now includes `/run/opengl-driver/share/vulkan/icd.d`. The daemon's tier check and the engines' backend choice both read it.

**CI.** `.github/workflows/nix.yml` runs `nix build` and `nix flake check`, whose smoke test checks three things:

- `dettivo --version` names the version;
- every engine answers `--help`;
- `ldd` resolves every shared object the binaries, the engines and the QML module load.

It runs on pull requests that touch the flake's inputs, nightly, on release tags and by hand. It is never part of the release gate.

**Installer.** `install.sh` on NixOS names the `nix profile add` command and the guide.

## Consequences

- **The driver probe.** It still counts any driver file as a Vulkan device, as it does on Arch. On a NixOS machine without a GPU, Mesa's software driver can satisfy it; the engines' own backend report stays the authority.
- **Build time.** Nothing is cached ahead of the user, so a first install compiles Dettivo on the user's machine: the engines, the workspace and the Qt apps. Nixpkgs' binary cache supplies every dependency. A binary cache for Dettivo itself, such as Cachix, needs an account and its signing key, and is left for a later decision.
- **Nix's own libraries.** The Nix build runs nixpkgs' Qt, compilers and libraries, not Arch's, so it is a second configuration to keep green. The nightly job catches drift there, and a red Nix job never blocks a pull request or a release.
- **Bumping sherpa-onnx.** Moving the sherpa-onnx pin also means updating `nix/sources.json` with the archives its CMake pins. The lint catches the crate pins; the offline build catches the CMake ones.
- **Outside the flake for now:**
  - a NixOS or home-manager module: the guide enables the units declaratively with `systemd.packages` and their `wantedBy`;
  - the CUDA diarization engines;
  - `aarch64-linux`;
  - non-NixOS hosts, where the store's Qt and Vulkan loader need host graphics drivers through a tool such as nixGL. On Arch, the signed repository of ADR 0113 is the way.
