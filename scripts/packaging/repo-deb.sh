#!/usr/bin/env bash
# Build a signed APT repository tree for one Debian/Ubuntu release (ADR 0113):
# the release's dettivo .deb under pool/main/d/dettivo/, Packages + Packages.gz,
# Release, detached Release.gpg and clearsigned InRelease, laid out as
# https://pkg.dettivo.dev/deb/<distro>/ serves it.
#
# Usage: scripts/packaging/repo-deb.sh <dettivo_*.deb> <debian-13|ubuntu-26.04> <out-dir>
# GNUPGHOME is the home scripts/packaging/signing-key.sh prepared, and the
# signing key is the one it recorded there. Prints the repository directory.
set -euo pipefail

package="${1:?usage: repo-deb.sh <package.deb> <debian-13|ubuntu-26.04> <out-dir>}"
distro="${2:?usage: repo-deb.sh <package.deb> <debian-13|ubuntu-26.04> <out-dir>}"
out="${3:?usage: repo-deb.sh <package.deb> <debian-13|ubuntu-26.04> <out-dir>}"
fail() { echo "repo-deb: $1" >&2; exit 1; }

case "$distro" in
  debian-13) suite="trixie" ;;
  ubuntu-26.04) suite="resolute" ;;
  *) fail "distro must be debian-13 or ubuntu-26.04 (got '$distro')" ;;
esac

[ -n "${GNUPGHOME:-}" ] || fail "GNUPGHOME is not set; run scripts/packaging/signing-key.sh first"
[ -s "$GNUPGHOME/signing-key" ] || fail "$GNUPGHOME/signing-key is missing; run scripts/packaging/signing-key.sh first"
key="$(head -n 1 "$GNUPGHOME/signing-key")"

for tool in apt-ftparchive gzip gpg sha256sum; do
  command -v "$tool" >/dev/null || fail "$tool is not installed"
done

name="$(basename "$package")"
case "$name" in
  dettivo_*-1."${suite}"_amd64.deb) ;;
  *) fail "$name is not a dettivo amd64 .deb for $distro ($suite)" ;;
esac
[ -f "$package" ] || fail "$package is missing"

dir="$out/deb/$distro"
[ ! -e "$dir" ] || [ -z "$(ls -A "$dir")" ] || fail "$dir is not empty"

sha12="$(sha256sum "$package" | cut -c1-12)"
pool="$dir/pool/main/d/dettivo/$sha12"
bin_dir="$dir/dists/$suite/main/binary-amd64"
dist_dir="$dir/dists/$suite"
mkdir -p "$pool" "$bin_dir"
cp "$package" "$pool/$name"

(
  cd "$dir"
  apt-ftparchive packages "pool/main/d/dettivo" >"dists/$suite/main/binary-amd64/Packages"
  gzip -knf -9 "dists/$suite/main/binary-amd64/Packages"
  apt-ftparchive \
    -o "APT::FTPArchive::Release::Origin=Dettivo" \
    -o "APT::FTPArchive::Release::Label=Dettivo" \
    -o "APT::FTPArchive::Release::Suite=$suite" \
    -o "APT::FTPArchive::Release::Codename=$suite" \
    -o "APT::FTPArchive::Release::Architectures=amd64" \
    -o "APT::FTPArchive::Release::Components=main" \
    -o "APT::FTPArchive::Release::Description=Dettivo for Linux ($distro)" \
    release "dists/$suite" >"dists/$suite/Release"
)

gpg --quiet --armor --detach-sign --digest-algo SHA256 --local-user "$key" \
  --output "$dist_dir/Release.gpg" "$dist_dir/Release"
gpg --quiet --clearsign --digest-algo SHA256 --local-user "$key" \
  --output "$dist_dir/InRelease" "$dist_dir/Release"

for file in "$pool/$name" "$bin_dir/Packages" "$bin_dir/Packages.gz" \
  "$dist_dir/Release" "$dist_dir/Release.gpg" "$dist_dir/InRelease"; do
  [ -f "$file" ] && [ ! -L "$file" ] || fail "$file is missing or not a regular file"
done
gpg --quiet --verify "$dist_dir/Release.gpg" "$dist_dir/Release" 2>/dev/null || fail "Release.gpg does not verify"
gpg --quiet --verify "$dist_dir/InRelease" 2>/dev/null || fail "InRelease does not verify"
grep -q "^Filename: pool/main/d/dettivo/$sha12/$name$" "$bin_dir/Packages" || fail "Packages does not list $sha12/$name"
echo "$dir"
