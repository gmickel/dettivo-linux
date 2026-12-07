# 0113. Releases publish a signed pacman repository at pkg.dettivo.dev

Status: Accepted 2026-12-07, amends 0069

## What this gives you

Arch and Omarchy users add Dettivo's repository once, with `install.sh` or `dettivo setup omarchy`, and from then on `pacman -Syu` brings each release, signed and checked. The one-off `pacman -U` package on GitHub stays for anyone who wants it.

## Situation

ADR 0069 made each release carry the pacman package the rig tested, because the AUR closed account registration in September 2026 and the AUR packages cannot be published. A package installed with `pacman -U` gets no updates, so every Arch user installs each release by hand, and the AUR is still closed. Users of other distributions have no package at all; this record covers the Arch part and sets up the hosting, the signing and the installer that the `.deb`, `.rpm` and Nix work builds on.

The hosting and the key exist:

- **Hosting.** A Cloudflare R2 bucket, `dettivo-packages`, served at `https://pkg.dettivo.dev` on its own domain, `dettivo.dev`, apart from the macOS product's site. GitHub Releases keeps the release notes and the standalone assets.
- **Signing.** A dedicated OpenPGP key, `Dettivo Release Signing <releases@dettivo.dev>`, master fingerprint `1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB`. The master key is certify-only and offline, backed up in the password manager. An Ed25519 signing subkey, expiring 2028-12-06, is the only secret part in CI, in the `GPG_PRIVATE_KEY` and `GPG_PASSPHRASE` secrets. The public key is at `https://pkg.dettivo.dev/KEY.gpg`.
- **Credentials.** `R2_ENDPOINT`, `R2_ACCESS_KEY_ID` and `R2_SECRET_ACCESS_KEY` write to the bucket.

## Decision

- **A signed repository per release.** `distribute.yml`'s `pacman-repo` job takes the release's `dettivo-bin-<version>-<pkgrel>-x86_64.pkg.tar.zst`, the package the rig installed and tested, and checks its `.sha256`. It signs it with a detached signature, and `repo-add --sign --include-sigs` writes a `dettivo` database that lists it alone and is signed too. The tree lands at `https://pkg.dettivo.dev/arch/x86_64/`. Users configure:

  ```ini
  [dettivo]
  SigLevel = Required DatabaseRequired
  Server = https://pkg.dettivo.dev/arch/$arch
  ```

  The database lists only the current release, so each publish builds the tree from the package alone; package files from earlier releases stay in the bucket.
- **The key is checked before it signs.** `scripts/packaging/signing-key.sh` imports the subkey into a private GnuPG home and refuses a key whose master fingerprint is not `1CFE6C25…4DDB` or whose signing key has 30 days or less left.
- **The upload is checked before it starts.** `scripts/packaging/repo-upload.sh` reads `KEY.gpg` from the site and refuses to upload unless it is the release key and every signature in the tree verifies against it. It never writes `KEY.gpg`. It uploads packages and their signatures first (cached for a year as immutable), then the databases (no-cache), then `install.sh`, and reads the public database back to compare.
- **An installer that asks.** `install.sh` at the repository root, also served at `https://pkg.dettivo.dev/install.sh`, reads `/etc/os-release`. On Arch and distributions built on it, on x86_64, it checks the published key's fingerprint, shows the repository block and every `sudo` command, and runs them only after a yes or with `--yes`; `--dry-run` runs nothing. It never builds from source. It refuses everything else with the reason: an architecture other than x86_64; a distribution whose Qt is older than 6.8 (ADR 0013); and one whose packages are not published yet.
- **`dettivo setup omarchy` offers the repository.** On a terminal it shows the same commands and asks; otherwise it reports the repository as not configured and names `install.sh`. Its other steps are unchanged.
- **The AUR stays ready.** `packaging/aur/` and the `aur` job in `distribute.yml` are unchanged and still wait for `AUR_PUBLISH`. `scripts/packaging/aur-status.sh` reports whether registration is open and whether `dettivo` and `dettivo-bin` are free.

### Supported distributions

| Distribution (x86_64) | Today | Planned |
|---|---|---|
| Arch Linux, Omarchy and Arch-based distributions | signed pacman repository and the `pacman -U` asset | |
| Debian 13 and newer, Ubuntu 25.10 and newer, Fedora, openSUSE Tumbleweed | refused by `install.sh` with that reason | signed apt and dnf repositories |
| NixOS | refused by `install.sh` | a Nix flake |
| Debian 12, Ubuntu 24.04 and older | refused: their Qt is older than 6.8 | not supported |
| aarch64 | refused | later |

## Consequences

- An Arch user who installed with `pacman -U` keeps that install: adding the repository makes the next release an ordinary upgrade of the same `dettivo-bin` package.
- The release key's custody is the release's trust. The CI secrets hold only the signing subkey, and a stolen subkey can be revoked from the offline master without changing the fingerprint users trusted. Rotation, before 2028-12-06 or after a leak, is a new subkey from the master, the public key re-exported to `KEY.gpg` and the two secrets replaced (docs/RELEASING.md). The release job refuses to sign once 30 days or fewer remain, so the expiry cannot lapse silently.
- The five secrets are repository-wide, readable by any workflow on the default branch. Moving them into a GitHub Environment (for example `pkg-publish`) that only tags and `main` can use narrows that; it is a settings change for the owner and needs no change here beyond naming the environment on the `pacman-repo` job.
- A release dry run does not reach `distribute.yml`, so rehearsals never touch the bucket. The packaging lint proves the repository with a throwaway key, including a real `pacman -Sy` and download under `SigLevel = Required DatabaseRequired` and a refusal of a tampered database.
- ADR 0069's install path is amended: the docs lead with the repository and keep `pacman -U` as the one-off.
