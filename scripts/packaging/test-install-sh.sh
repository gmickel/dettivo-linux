#!/usr/bin/env bash
# install.sh proves its decisions without root or a network (ADR 0113): on
# Arch and its derivatives it checks the key's fingerprint and plans the
# signed repository and the install; it refuses another key, another
# architecture, a distribution whose Qt is older than 6.8 (for good) and
# one whose packages are not published yet, each with its reason; with
# the repository already configured it skips that step; and without a
# terminal or --yes it changes nothing. Every case runs with --dry-run or
# stops before a command.
#
# Usage: scripts/packaging/test-install-sh.sh
# Skips (exit 0) without gpg.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
installer="$root/install.sh"
command -v gpg >/dev/null || { echo "test-install-sh: skipped, gpg is not installed"; exit 0; }
work="$(mktemp -d)"
trap 'gpgconf --homedir "$work/maker" --kill all 2>/dev/null || true; rm -rf "$work"' EXIT
fail() { echo "test-install-sh: $1" >&2; exit 1; }

# A throwaway key published at a file:// base, and another for the
# mismatch case.
mkdir -m 700 "$work/maker"
GNUPGHOME="$work/maker" gpg --batch --quiet --passphrase '' --quick-generate-key "Install Test <i@example.invalid>" ed25519 sign never 2>/dev/null
fpr="$(GNUPGHOME="$work/maker" gpg --with-colons --list-keys 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
mkdir -p "$work/base"
GNUPGHOME="$work/maker" gpg --armor --export >>"$work/base/KEY.gpg" 2>/dev/null

os() { # os <file> <lines...>: an os-release
  local file="$work/$1"
  shift
  printf '%s\n' "$@" >>"$file"
  echo "$file"
}
arch="$(os arch ID=arch 'PRETTY_NAME="Arch Linux"')"
omarchy="$(os omarchy ID=arch 'NAME="Omarchy"')"
cachy="$(os cachy ID=cachyos ID_LIKE=arch 'PRETTY_NAME="CachyOS Linux"')"
debian12="$(os debian12 ID=debian 'VERSION_ID="12"' 'PRETTY_NAME="Debian GNU/Linux 12 (bookworm)"')"
debian13="$(os debian13 ID=debian 'VERSION_ID="13"' 'PRETTY_NAME="Debian GNU/Linux 13 (trixie)"')"
ubuntu2404="$(os ubuntu2404 ID=ubuntu ID_LIKE=debian 'VERSION_ID="24.04"' 'PRETTY_NAME="Ubuntu 24.04.3 LTS"')"
ubuntu2604="$(os ubuntu2604 ID=ubuntu ID_LIKE=debian 'VERSION_ID="26.04"' 'PRETTY_NAME="Ubuntu 26.04 LTS"')"
fedora="$(os fedora ID=fedora 'VERSION_ID=44' 'PRETTY_NAME="Fedora Linux 44"')"
tumbleweed="$(os tumbleweed ID=opensuse-tumbleweed 'ID_LIKE="opensuse suse"' 'PRETTY_NAME="openSUSE Tumbleweed"')"
nixos="$(os nixos ID=nixos 'PRETTY_NAME="NixOS 25.11"')"
gentoo="$(os gentoo ID=gentoo 'PRETTY_NAME="Gentoo Linux"')"
printf '[options]\nArchitecture = auto\n' >>"$work/pacman.conf"
printf '[options]\n\n[dettivo]\nServer = x\n' >>"$work/pacman-configured.conf"

run() { # run <os-release> [args...]: output and status, never root's
  local release="$1"
  shift
  DETTIVO_PKG_BASE="file://$work/base" DETTIVO_INSTALL_KEY_FINGERPRINT="${FINGERPRINT:-$fpr}" \
    DETTIVO_OS_RELEASE="$release" DETTIVO_PACMAN_CONF="${PACMAN_CONF:-$work/pacman.conf}" \
    DETTIVO_ARCH="${ARCH:-x86_64}" sh "$installer" "$@" </dev/null 2>&1
}
expect() { # expect <status> <text> <os-release> [args...]
  local want="$1" text="$2" out status=0
  shift 2
  out="$(run "$@")" || status=$?
  [ "$status" = "$want" ] || fail "$(basename "$1") $*: exit $status, wanted $want:
$out"
  printf '%s\n' "$out" | grep -qF -- "$text" || fail "$(basename "$1") $*: no \"$text\" in:
$out"
}

# Arch and its derivatives: the key checks out and the plan is printed.
expect 0 "pacman-key --lsign-key $fpr" "$arch" --dry-run
expect 0 "Server = file://$work/base/arch/\$arch" "$arch" --dry-run
expect 0 "pacman -Syu --needed dettivo-bin" "$omarchy" --dry-run
expect 0 "Dry run: nothing was changed." "$cachy" --dry-run
expect 0 "pacman -Syu --needed --noconfirm dettivo-bin" "$arch" --dry-run --yes
out="$(run "$arch" --dry-run)"
printf '%s\n' "$out" | grep -q "tee -a $work/pacman.conf" || fail "an unconfigured system must get the repository block"
out="$(PACMAN_CONF="$work/pacman-configured.conf" run "$arch" --dry-run)"
printf '%s\n' "$out" | grep -q "already lists the \[dettivo\] repository" || fail "a configured repository must be reported"
printf '%s\n' "$out" | grep -q "tee -a" && fail "a configured repository must not be added again"
[ "$(wc -l <"$work/pacman.conf")" = 2 ] || fail "a dry run must not touch pacman.conf"

# The key must be Dettivo's.
FINGERPRINT=1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB expect 1 "not Dettivo's release key" "$arch" --dry-run

# Without a terminal and without --yes, nothing runs.
expect 1 "No terminal to ask on" "$arch"

# Refusals, each with its reason.
ARCH=aarch64 expect 1 "aarch64 is not supported yet" "$arch" --dry-run
expect 1 "ships a Qt older than 6.8" "$debian12" --dry-run
expect 1 "ships a Qt older than 6.8" "$ubuntu2404" --dry-run
expect 1 "are not published yet" "$debian13" --dry-run
expect 1 "are not published yet" "$ubuntu2604" --dry-run
expect 1 "are not published yet" "$fedora" --dry-run
expect 1 "are not published yet" "$tumbleweed" --dry-run
expect 1 "a Nix flake is planned" "$nixos" --dry-run
expect 1 "Dettivo publishes packages for Arch Linux" "$gentoo" --dry-run
expect 1 "is missing, so the distribution is unknown" "$work/none" --dry-run
expect 2 "unknown option --force" "$arch" --force

echo "test-install-sh: ok"
