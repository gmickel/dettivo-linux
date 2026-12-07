# 0113. Releases publish a signed pacman repository at pkg.dettivo.dev

Status: Accepted 2026-12-07, amends 0069

## What this gives you

Arch, Omarchy, Debian 13, Ubuntu 26.04 LTS, Fedora and openSUSE Tumbleweed users add Dettivo's signed repository once, with `install.sh` (or `dettivo setup omarchy` on Omarchy), and from then on their system package manager (`pacman`, `apt`, `dnf` or `zypper`) brings each release, signed and checked. The standalone package assets on GitHub Releases stay for anyone who wants a one-off install.

## Situation

ADR 0069 made each release carry the pacman package the rig tested, because the AUR closed account registration in September 2026 and the AUR packages cannot be published. A package installed with `pacman -U` gets no updates, so every Arch user installs each release by hand, and the AUR is still closed. Users of other distributions have no package at all; this record covers the Arch part and sets up the hosting, the signing and the installer that the `.deb`, `.rpm` and Nix work builds on.

The hosting and the key exist:

- **Hosting.** A Cloudflare R2 bucket, `dettivo-packages`, served at `https://pkg.dettivo.dev` on its own domain, `dettivo.dev`, apart from the macOS product's site. GitHub Releases keeps the release notes and the standalone assets.
- **Signing.** A dedicated OpenPGP key, `Dettivo Release Signing <releases@dettivo.dev>`, master fingerprint `1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB`. The master key is certify-only and offline, backed up in the password manager. An Ed25519 signing subkey, expiring 2028-12-06, is the only secret part in CI, in the `GPG_PRIVATE_KEY` and `GPG_PASSPHRASE` secrets. The public key is at `https://pkg.dettivo.dev/KEY.gpg`.
- **Credentials.** `R2_ENDPOINT`, `R2_ACCESS_KEY_ID` and `R2_SECRET_ACCESS_KEY` write to the bucket.

## Decision

- **A signed repository per release.** `distribute.yml`'s `pacman-repo` job takes the release's `dettivo-bin-<version>-<pkgrel>-x86_64.pkg.tar.zst`, the package the rig installed and tested, and checks its `.sha256`, which must name that package. It signs it with a detached signature, and `repo-add --sign --include-sigs` writes a `dettivo` database that lists it alone and is signed too. The tree lands at `https://pkg.dettivo.dev/arch/x86_64/`. Users configure:

  ```ini
  [dettivo]
  SigLevel = Required DatabaseRequired TrustedOnly
  Server = https://pkg.dettivo.dev/arch/$arch
  ```

  The database lists only the current release, so each publish builds the tree from the package alone; package files from earlier releases stay in the bucket.
- **The key is checked before it signs.** `scripts/packaging/signing-key.sh` imports the subkey into a private GnuPG home and refuses a key whose master fingerprint is not `1CFE6C25…4DDB`. It picks the signing subkey itself, the valid one that expires last, refuses when that has 30 days or less left, and records it so every signature names it explicitly (`<fingerprint>!`), never a subkey gpg would pick.
- **The upload is checked before it starts, and undone if it stops.** `scripts/packaging/repo-upload.sh` refuses to write anything unless the tree holds exactly the package, the four database files and a signature for each; `KEY.gpg` on the site holds one key, the release key; every signature verifies and names the release key as its primary; and the package is not older than the one the live database lists (a dispatch with `allow_downgrade` rolls back on purpose). It never writes `KEY.gpg`. It uploads the package and its signature first (cached for a year as immutable), then each database with its signature (no-cache). It reads the live databases before writing anything (a read error other than "not there" stops the publish) and puts them back if the job stops before the new ones are all up, so a failed publish never leaves a database with another release's signature. A client that syncs in the seconds between the two writes of a successful publish can still see them mismatch; its next sync succeeds. Then it reads the public database back, compares it and checks its signature. A signature counts only when gpg reports it good, by a signing key that is neither expired nor revoked, with the release key as its primary.
- **An installer that asks.** `install.sh` lives at the repository root and is run from GitHub (`https://raw.githubusercontent.com/gmickel/dettivo-linux/main/install.sh`), never from the package host, so the bucket's credentials cannot change the code users run. It reads `/etc/os-release`. On Arch and distributions built on it, Debian 13, Ubuntu 26.04 LTS, Fedora and openSUSE Tumbleweed, on x86_64 with Qt 6.8 or newer, it checks that `KEY.gpg` holds the release key alone, verifies any existing Dettivo repository configuration (refusing one that points elsewhere or does not enforce signatures), lists the repository block and every `sudo` command, and runs them after one yes or with `--yes`; `--dry-run` changes nothing. It installs `dettivo/dettivo-bin` on Arch and `dettivo` on Debian, Ubuntu, Fedora and openSUSE, and never builds from source. It refuses everything else with the reason: an architecture other than x86_64; a distribution whose Qt is older than 6.8 (ADR 0013); interim Ubuntu releases older than 26.04 LTS; openSUSE Leap; and NixOS (which uses the Nix flake).
- **Signed APT and RPM repositories on the same host and key.** Native builds in pinned containers (`.github/workflows/packaging-distros.yml`) build `dettivo` for Debian 13 (`trixie`), Ubuntu 26.04 LTS (`resolute`), Fedora (44, tested on 44 and 45) and openSUSE Tumbleweed so each package links that distribution's own Qt 6, glibc, LayerShellQt and PipeWire ABI, and prove each package in a clean container against a locally signed repository (`install-test-distro.sh`: manifest check, offscreen Qt render, `dettivo --json doctor` and mock-microphone dictation). `distribute.yml`'s `deb-repo` and `rpm-repo` jobs import the same release subkey with `signing-key.sh` and publish separate per-distribution trees with the same pre-upload checks, downgrade guard, immutable-package-first / no-cache-metadata-last ordering, live rollback and post-publish read-back (`repo-r2.sh`, `repo-deb-upload.sh`, `repo-rpm-upload.sh`):
  - `https://pkg.dettivo.dev/deb/debian-13/` (suite `trixie`, signed `InRelease` and `Release.gpg`)
  - `https://pkg.dettivo.dev/deb/ubuntu-26.04/` (suite `resolute`, signed `InRelease` and `Release.gpg`)
  - `https://pkg.dettivo.dev/rpm/fedora/x86_64/` (signed RPM and `repodata/repomd.xml.asc`)
  - `https://pkg.dettivo.dev/rpm/opensuse/x86_64/` (signed RPM and `repodata/repomd.xml.asc`)
- **`rpmsign` modifies the RPM header in place.** Both `.pkg.tar.zst` (detached `.sig`) and `.deb` (SHA-256 inside signed `Packages`/`Release`/`InRelease`) stay byte-identical between GitHub Releases and `pkg.dettivo.dev`. RPM packages embed the OpenPGP signature inside the RPM header (`rpmsign --addsign`), so the signed `.rpm` published under `https://pkg.dettivo.dev/rpm/` has a different SHA-256 than the unsigned `.rpm` asset and `.rpm.sha256` on GitHub Releases. Repository clients verify the embedded signature with `gpgcheck=1` and `repo_gpgcheck=1` against `KEY.gpg`.
- **`dettivo setup omarchy` offers the repository.** It reads the same entry through `pacman-conf`. When there is none, a terminal is shown the same commands and asked; otherwise the step names the installer. A conflicting entry is a failed step to fix by hand. `--check` reports the repository read-only, and its other steps are unchanged.
- **The AUR stays ready.** `packaging/aur/` and the `aur` job in `distribute.yml` are unchanged and still wait for `AUR_PUBLISH`. `scripts/packaging/aur-status.sh` reports whether registration is open and whether `dettivo` and `dettivo-bin` are free.

### Supported distributions

| Distribution (x86_64) | Today | Planned |
|---|---|---|
| Arch Linux, Omarchy and Arch-based distributions | signed pacman repository and the `pacman -U` asset | |
| Debian 13 (trixie) and Ubuntu 26.04 LTS (resolute) | signed APT repositories and `.deb` release assets (`dettivo`) | |
| Fedora (44, 45) and openSUSE Tumbleweed | signed DNF/zypper repositories and `.rpm` release assets (`dettivo`) | |
| NixOS | Nix flake ([ADR 0114](0114-a-nix-flake-builds-dettivo-from-the-pinned-sources.md)) | |
| Debian 12, Ubuntu 24.10 and older, openSUSE Leap | refused: their Qt is older than 6.8 | not supported |
| aarch64 | refused | later |

## Consequences

- An Arch user who installed with `pacman -U` keeps that install: adding the repository makes the next release an ordinary upgrade of the same `dettivo-bin` package.
- The release key's custody is the release's trust. The CI secrets hold only the signing subkey, and a stolen subkey can be revoked from the offline master without changing the fingerprint users trusted. The job refuses to sign once 30 days or fewer remain, so the expiry cannot lapse silently. Rotation, or a later expiry for the same subkey, needs one more step on every client: pacman verifies with the public key in its own keyring, so clients must fetch the updated `KEY.gpg` (re-running the installer or `pacman-key --add` does it; the trust in the fingerprint carries over) before releases are signed with the new subkey. `docs/RELEASING.md` orders the steps. Delivering the updated key through the package itself, as a keyring package does, is follow-up work due well before 2028-12-06.
- The five secrets are repository-wide, readable by any workflow on the default branch. Moving them into a GitHub Environment (for example `pkg-publish`) that only tags and `main` can use narrows that; it is a settings change for the owner and needs no change here beyond naming the environment on the `pacman-repo` job.
- A release dry run does not reach `distribute.yml`, so rehearsals never touch the bucket. The packaging lint proves the repository with a throwaway key, including a real `pacman -Sy` and download under `SigLevel = Required DatabaseRequired`, a refusal of a tampered database, and publishes to a stand-in bucket that fails half way.
- A dispatch of an older release no longer replaces a newer one by accident, and a cancelled or failed publish leaves the previous release's database and signature in place.
- ADR 0069's install path is amended: the docs lead with the repository and keep `pacman -U` as the one-off.
