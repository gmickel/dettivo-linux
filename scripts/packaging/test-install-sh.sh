#!/usr/bin/env bash
# install.sh proves its decisions without root or a network (ADR 0113): on
# Arch and its derivatives, Debian 13, Ubuntu 26.04 LTS, Fedora and openSUSE
# Tumbleweed it checks the key and plans the signed repository and package
# install; it refuses a key file that is another key or holds more than one,
# another architecture, a Qt older than 6.8, older distributions (Debian 12,
# Ubuntu 24.04, Ubuntu 25.04, openSUSE Leap), NixOS, and existing repository
# files pointing elsewhere or missing signature enforcement; and without a
# terminal or --yes it changes nothing. Every case runs with --dry-run or
# stops before a command.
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
fedora44="$(os fedora44 ID=fedora 'VERSION_ID=44' 'PRETTY_NAME="Fedora Linux 44"')"
fedora45="$(os fedora45 ID=fedora 'VERSION_ID=45' 'PRETTY_NAME="Fedora Linux 45"')"
tumbleweed="$(os tumbleweed ID=opensuse-tumbleweed 'ID_LIKE="opensuse suse"' 'PRETTY_NAME="openSUSE Tumbleweed"')"
leap="$(os leap ID=opensuse-leap 'ID_LIKE="suse opensuse"' 'VERSION_ID="15.6"' 'PRETTY_NAME="openSUSE Leap 15.6"')"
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

# Sample existing APT, DNF and zypper repository files.
apt_ok="$work/apt-ok.sources"
cat >"$apt_ok" <<EOF
Types: deb
URIs: file://$work/base/deb/debian-13
Suites: trixie
Components: main
Architectures: amd64
Signed-By: /usr/share/keyrings/dettivo-archive-keyring.gpg
EOF
apt_bad_uri="$work/apt-bad-uri.sources"
sed "s|file://$work/base|https://mirror.example.invalid|" "$apt_ok" >"$apt_bad_uri"
apt_no_sig="$work/apt-no-sig.sources"
grep -v '^Signed-By:' "$apt_ok" >"$apt_no_sig"
apt_trusted_yes="$work/apt-trusted-yes.sources"
{ cat "$apt_ok"; echo "Trusted: yes"; } >"$apt_trusted_yes"
apt_indented_sig="$work/apt-indented-sig.sources"
sed 's/^Signed-By:/ Signed-By:/' "$apt_ok" >"$apt_indented_sig"

dnf_ok="$work/dnf-ok.repo"
cat >"$dnf_ok" <<EOF
[dettivo]
name=Dettivo for Linux
baseurl=file://$work/base/rpm/fedora/\$basearch
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
EOF
dnf_no_repo_sig="$work/dnf-no-repo-sig.repo"
sed 's/repo_gpgcheck=1/repo_gpgcheck=0/' "$dnf_ok" >"$dnf_no_repo_sig"
dnf_pkg_gpg_off="$work/dnf-pkg-gpg-off.repo"
{ cat "$dnf_ok"; echo "pkg_gpgcheck=0"; } >"$dnf_pkg_gpg_off"

zypp_ok="$work/zypp-ok.repo"
cat >"$zypp_ok" <<EOF
[dettivo]
name=Dettivo for Linux
baseurl=file://$work/base/rpm/opensuse/\$basearch
enabled=1
autorefresh=1
gpgcheck=1
repo_gpgcheck=1
pkg_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo
EOF
zypp_bad_url="$work/zypp-bad-url.repo"
sed "s|file://$work/base|https://mirror.example.invalid|" "$zypp_ok" >"$zypp_bad_url"
zypp_no_pkg_sig="$work/zypp-no-pkg-sig.repo"
grep -v '^pkg_gpgcheck=' "$zypp_ok" >"$zypp_no_pkg_sig"

run() { # run <os-release> [args...]: output and status
  local release="$1"
  shift
  local detach=()
  command -v setsid >/dev/null && detach=(setsid -w)
  DETTIVO_PKG_BASE="${BASE:-file://$work/base}" DETTIVO_INSTALL_KEY_FINGERPRINT="${FINGERPRINT:-$fpr}" \
    DETTIVO_OS_RELEASE="$release" DETTIVO_PACMAN_CONF="${PACMAN_CONF:-$fresh}" \
    DETTIVO_APT_SOURCES="${APT_SOURCES:-$work/missing-apt.sources}" \
    DETTIVO_DNF_REPO="${DNF_REPO:-$work/missing-dnf.repo}" \
    DETTIVO_ZYPP_REPO="${ZYPP_REPO:-$work/missing-zypp.repo}" \
    DETTIVO_ARCH="${ARCH:-x86_64}" DETTIVO_QT_VERSION="${QT:-6.12.1-1}" "${detach[@]}" sh "$installer" "$@" </dev/null 2>&1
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

# Existing Arch entry, as pacman resolves it, includes and all.
out="$(PACMAN_CONF="$included" run "$arch" --dry-run)" || fail "Dettivo's own entry in an include must be accepted: $out"
printf '%s\n' "$out" | grep -q "already lists the signed \[dettivo\] repository" || fail "an included entry must be found"
printf '%s\n' "$out" | grep -q "tee -a" && fail "a configured repository must not be added again"
PACMAN_CONF="$elsewhere" expect 1 "not file://$work/base/arch/\$arch" "$arch" --dry-run
PACMAN_CONF="$unsigned" expect 1 "without PackageRequired" "$arch" --dry-run
PACMAN_CONF="$trustall" expect 1 "without PackageTrustedOnly" "$arch" --dry-run
PACMAN_CONF="$second" expect 1 "https://mirror.example.invalid/arch/x86_64" "$arch" --dry-run

# Debian 13 & Ubuntu 26.04 LTS: signed DEB822 repository and apt-get install dettivo.
QT="6.8.2+dfsg-9+deb13u2" expect 0 "URIs: file://$work/base/deb/debian-13" "$debian13" --dry-run
QT="6.8.2+dfsg-9+deb13u2" expect 0 "Suites: trixie" "$debian13" --dry-run
QT="6.8.2+dfsg-9+deb13u2" expect 0 "apt-get install -y dettivo" "$debian13" --dry-run --yes
QT="6.10.2+dfsg-7" expect 0 "URIs: file://$work/base/deb/ubuntu-26.04" "$ubuntu2604" --dry-run
QT="6.10.2+dfsg-7" expect 0 "Suites: resolute" "$ubuntu2604" --dry-run
APT_SOURCES="$apt_ok" expect 0 "already lists the signed Dettivo repository" "$debian13" --dry-run
APT_SOURCES="$apt_bad_uri" expect 1 "does not match Dettivo's signed APT configuration" "$debian13" --dry-run
APT_SOURCES="$apt_no_sig" expect 1 "does not match Dettivo's signed APT configuration" "$debian13" --dry-run
APT_SOURCES="$apt_trusted_yes" expect 1 "does not match Dettivo's signed APT configuration" "$debian13" --dry-run
APT_SOURCES="$apt_indented_sig" expect 1 "does not match Dettivo's signed APT configuration" "$debian13" --dry-run

# Fedora 44/45: signed DNF repository with gpgcheck=1 + repo_gpgcheck=1 + local key.
QT="6.10.2" expect 0 "baseurl=file://$work/base/rpm/fedora/\$basearch" "$fedora44" --dry-run
QT="6.10.2" expect 0 "gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-dettivo" "$fedora44" --dry-run
QT="6.11.2" expect 0 "dnf -y --refresh install dettivo" "$fedora45" --dry-run --yes
QT="6.10.2" expect 0 "repo_gpgcheck=1" "$fedora44" --dry-run
DNF_REPO="$dnf_ok" expect 0 "already lists the signed [dettivo] repository" "$fedora44" --dry-run
DNF_REPO="$dnf_no_repo_sig" expect 1 "does not match Dettivo's signed DNF configuration" "$fedora44" --dry-run
DNF_REPO="$dnf_pkg_gpg_off" expect 1 "does not match Dettivo's signed DNF configuration" "$fedora44" --dry-run

# openSUSE Tumbleweed: signed zypper repository with gpgcheck=1 + repo_gpgcheck=1 + local key.
QT="6.12.1-1.1" expect 0 "baseurl=file://$work/base/rpm/opensuse/\$basearch" "$tumbleweed" --dry-run
QT="6.12.1-1.1" expect 0 "zypper --non-interactive --gpg-auto-import-keys refresh dettivo" "$tumbleweed" --dry-run --yes
QT="6.12.1-1.1" expect 0 "zypper --non-interactive install --from dettivo dettivo" "$tumbleweed" --dry-run --yes
ZYPP_REPO="$zypp_ok" expect 0 "already lists the signed [dettivo] repository" "$tumbleweed" --dry-run
ZYPP_REPO="$zypp_bad_url" expect 1 "does not match Dettivo's signed zypper configuration" "$tumbleweed" --dry-run
ZYPP_REPO="$zypp_no_pkg_sig" expect 1 "does not match Dettivo's signed zypper configuration" "$tumbleweed" --dry-run

# The key must be Dettivo's, and alone.
FINGERPRINT=1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB expect 1 "not Dettivo's release key" "$arch" --dry-run
BASE="file://$work/base-two" expect 1 "holds 2 keys" "$debian13" --dry-run

# Without a terminal and without --yes, nothing runs.
expect 1 "No terminal to ask on" "$arch"
expect 1 "No terminal to ask on" "$debian13"

# Refusals, each with its reason.
ARCH=aarch64 expect 1 "aarch64 is not supported yet" "$arch" --dry-run
QT=6.7.3-1 expect 1 "offers Qt 6.7.3; Dettivo needs Qt 6.8 or newer" "$cachy" --dry-run
QT=6.7.3+dfsg-1 expect 1 "offers Qt 6.7.3; Dettivo needs Qt 6.8 or newer" "$debian13" --dry-run
QT=6.7.3 expect 1 "offers Qt 6.7.3; Dettivo needs Qt 6.8 or newer" "$fedora44" --dry-run
expect 1 "ships a Qt older than 6.8" "$debian12" --dry-run
expect 1 "ships a Qt older than 6.8" "$ubuntu2404" --dry-run
expect 1 "Ubuntu 26.04 LTS" "$ubuntu2504" --dry-run
expect 1 "openSUSE Tumbleweed" "$leap" --dry-run
expect 1 "flakes' profile add github:gmickel/dettivo-linux" "$nixos" --dry-run
expect 1 "Dettivo publishes packages for Arch Linux" "$gentoo" --dry-run
expect 1 "is missing, so the distribution is unknown" "$work/none" --dry-run
expect 2 "unknown option --force" "$arch" --force

echo "test-install-sh: ok"
