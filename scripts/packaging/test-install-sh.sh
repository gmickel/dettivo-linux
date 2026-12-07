#!/usr/bin/env bash
# install.sh proves its decisions without root or a network (ADR 0113): on
# Arch and its derivatives it checks the key and plans the signed
# repository and the install of dettivo/dettivo-bin; it refuses a key file
# that is another key or holds more than one, another architecture, a Qt
# older than 6.8, a distribution whose Qt is older (for good) and one whose
# packages are not published yet, each with its reason; it reads the
# repository pacman actually resolves, so an existing [dettivo] entry is
# kept when it is Dettivo's and refused when any server points elsewhere
# or it does not require trusted signatures on packages and database; and
# without a terminal or --yes it changes nothing. Every case runs with --dry-run or stops before a command.
#
# Usage: scripts/packaging/test-install-sh.sh
# Skips (exit 0) without gpg or pacman-conf.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
installer="$root/install.sh"
for tool in gpg pacman-conf; do
  command -v "$tool" >/dev/null || { echo "test-install-sh: skipped, $tool is not installed"; exit 0; }
done
work="$(mktemp -d)"
cleanup() {
  for home in "$work"/maker-*; do gpgconf --homedir "$home" --kill all 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "test-install-sh: $1" >&2; exit 1; }

# Throwaway keys published at file:// bases: the expected one alone, and
# the expected one with another beside it.
key() { # key <name>: generate, print the fingerprint
  mkdir -m 700 "$work/maker-$1"
  GNUPGHOME="$work/maker-$1" gpg --batch --quiet --passphrase '' --quick-generate-key "Install Test $1 <i@example.invalid>" ed25519 sign never 2>/dev/null
  GNUPGHOME="$work/maker-$1" gpg --with-colons --list-keys 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }'
}
fpr="$(key good)"
key extra >/dev/null
mkdir -p "$work/base" "$work/base-two"
GNUPGHOME="$work/maker-good" gpg --armor --export >>"$work/base/KEY.gpg" 2>/dev/null
cat "$work/base/KEY.gpg" >>"$work/base-two/KEY.gpg"
GNUPGHOME="$work/maker-extra" gpg --armor --export >>"$work/base-two/KEY.gpg" 2>/dev/null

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
ubuntu2504="$(os ubuntu2504 ID=ubuntu ID_LIKE=debian 'VERSION_ID="25.04"' 'PRETTY_NAME="Ubuntu 25.04"')"
ubuntu2604="$(os ubuntu2604 ID=ubuntu ID_LIKE=debian 'VERSION_ID="26.04"' 'PRETTY_NAME="Ubuntu 26.04 LTS"')"
fedora="$(os fedora ID=fedora 'VERSION_ID=44' 'PRETTY_NAME="Fedora Linux 44"')"
tumbleweed="$(os tumbleweed ID=opensuse-tumbleweed 'ID_LIKE="opensuse suse"' 'PRETTY_NAME="openSUSE Tumbleweed"')"
nixos="$(os nixos ID=nixos 'PRETTY_NAME="NixOS 25.11"')"
gentoo="$(os gentoo ID=gentoo 'PRETTY_NAME="Gentoo Linux"')"
conf() { # conf <name> <repository lines...>: a pacman.conf
  local file="$work/$1.conf"
  shift
  printf '%s\n' "[options]" "Architecture = x86_64" "" "$@" >>"$file"
  echo "$file"
}
fresh="$(conf fresh)"
mkdir -p "$work/pacman.d"
printf '%s\n' "[dettivo]" "SigLevel = Required DatabaseRequired TrustedOnly" "Server = file://$work/base/arch/\$arch" >>"$work/pacman.d/dettivo.conf"
included="$(conf included "Include = $work/pacman.d/*.conf")"
elsewhere="$(conf elsewhere "[dettivo]" "Server = https://mirror.example.invalid/arch/\$arch")"
unsigned="$(conf unsigned "[dettivo]" "SigLevel = Never" "Server = file://$work/base/arch/\$arch")"
trustall="$(conf trustall "[dettivo]" "SigLevel = PackageRequired DatabaseNever TrustAll" "Server = file://$work/base/arch/\$arch")"
second="$(conf second "[dettivo]" "SigLevel = Required DatabaseRequired TrustedOnly" "Server = file://$work/base/arch/\$arch" "Server = https://mirror.example.invalid/arch/\$arch")"

run() { # run <os-release> [args...]: output and status
  local release="$1"
  shift
  DETTIVO_PKG_BASE="${BASE:-file://$work/base}" DETTIVO_INSTALL_KEY_FINGERPRINT="${FINGERPRINT:-$fpr}" \
    DETTIVO_OS_RELEASE="$release" DETTIVO_PACMAN_CONF="${PACMAN_CONF:-$fresh}" \
    DETTIVO_ARCH="${ARCH:-x86_64}" DETTIVO_QT_VERSION="${QT:-6.12.1-1}" sh "$installer" "$@" </dev/null 2>&1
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
expect 0 "pacman -Syu --needed dettivo/dettivo-bin" "$omarchy" --dry-run
expect 0 "Dry run: nothing was changed." "$cachy" --dry-run
expect 0 "pacman -Syu --needed --noconfirm dettivo/dettivo-bin" "$arch" --dry-run --yes
expect 0 "tee -a $fresh" "$arch" --dry-run
[ "$(wc -l <"$fresh")" = 3 ] || fail "a dry run must not touch pacman.conf"

# An existing entry, as pacman resolves it, includes and all.
out="$(PACMAN_CONF="$included" run "$arch" --dry-run)" || fail "Dettivo's own entry in an include must be accepted: $out"
printf '%s\n' "$out" | grep -q "already lists the signed \[dettivo\] repository" || fail "an included entry must be found"
printf '%s\n' "$out" | grep -q "tee -a" && fail "a configured repository must not be added again"
PACMAN_CONF="$elsewhere" expect 1 "not file://$work/base/arch/\$arch" "$arch" --dry-run
PACMAN_CONF="$unsigned" expect 1 "without PackageRequired" "$arch" --dry-run
PACMAN_CONF="$trustall" expect 1 "without PackageTrustedOnly" "$arch" --dry-run
PACMAN_CONF="$second" expect 1 "https://mirror.example.invalid/arch/x86_64" "$arch" --dry-run

# The key must be Dettivo's, and alone.
FINGERPRINT=1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB expect 1 "not Dettivo's release key" "$arch" --dry-run
BASE="file://$work/base-two" expect 1 "holds 2 keys" "$arch" --dry-run

# Without a terminal and without --yes, nothing runs.
expect 1 "No terminal to ask on" "$arch"

# Refusals, each with its reason.
ARCH=aarch64 expect 1 "aarch64 is not supported yet" "$arch" --dry-run
QT=6.7.3-1 expect 1 "offers Qt 6.7.3; Dettivo needs Qt 6.8 or newer" "$cachy" --dry-run
expect 1 "ships a Qt older than 6.8" "$debian12" --dry-run
expect 1 "ships a Qt older than 6.8" "$ubuntu2404" --dry-run
expect 1 "are not published yet" "$ubuntu2504" --dry-run
expect 1 "are not published yet" "$debian13" --dry-run
expect 1 "are not published yet" "$ubuntu2604" --dry-run
expect 1 "are not published yet" "$fedora" --dry-run
expect 1 "are not published yet" "$tumbleweed" --dry-run
expect 1 "flakes' profile add github:gmickel/dettivo-linux" "$nixos" --dry-run
expect 1 "Dettivo publishes packages for Arch Linux" "$gentoo" --dry-run
expect 1 "is missing, so the distribution is unknown" "$work/none" --dry-run
expect 2 "unknown option --force" "$arch" --force

echo "test-install-sh: ok"
