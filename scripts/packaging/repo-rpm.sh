#!/usr/bin/env bash
# Build a signed DNF/zypper RPM repository tree for one Fedora or openSUSE
# release (ADR 0113): signs the dettivo .rpm in place with rpmsign using the
# subkey chosen by signing-key.sh, places it at a content-addressed path
# packages/<sha12>/<name> (so republishing never overwrites an immutable URL),
# generates repodata with createrepo_c, and detach-signs
# repodata/repomd.xml -> repodata/repomd.xml.asc.
#
# Note: rpmsign modifies the RPM signature header in place, so the signed RPM
# in the repository has a different SHA-256 than the unsigned .rpm asset
# published on GitHub Releases (ADR 0113).
#
# Usage: scripts/packaging/repo-rpm.sh <dettivo-*.x86_64.rpm> <fedora|opensuse> <out-dir>
# GNUPGHOME is the home scripts/packaging/signing-key.sh prepared, and the
# signing key is the one it recorded there. Prints the repository directory.
set -euo pipefail

package="${1:?usage: repo-rpm.sh <package.rpm> <fedora|opensuse> <out-dir>}"
distro="${2:?usage: repo-rpm.sh <package.rpm> <fedora|opensuse> <out-dir>}"
out="${3:?usage: repo-rpm.sh <package.rpm> <fedora|opensuse> <out-dir>}"
fail() { echo "repo-rpm: $1" >&2; exit 1; }

case "$distro" in
  fedora|opensuse) ;;
  *) fail "distro must be fedora or opensuse (got '$distro')" ;;
esac

[ -n "${GNUPGHOME:-}" ] || fail "GNUPGHOME is not set; run scripts/packaging/signing-key.sh first"
[ -s "$GNUPGHOME/signing-key" ] || fail "$GNUPGHOME/signing-key is missing; run scripts/packaging/signing-key.sh first"
[ -f "$GNUPGHOME/passphrase" ] || fail "$GNUPGHOME/passphrase is missing; run scripts/packaging/signing-key.sh first"
key="$(head -n 1 "$GNUPGHOME/signing-key")"

for tool in rpmsign rpmkeys createrepo_c gpg sha256sum; do
  command -v "$tool" >/dev/null || fail "$tool is not installed"
done

name="$(basename "$package")"
case "$name" in
  dettivo-*-*.x86_64.rpm) ;;
  *) fail "$name is not a dettivo x86_64 RPM" ;;
esac
case "$name" in *-debug*.rpm) fail "$name is a debug package" ;; esac
[ -f "$package" ] || fail "$package is missing"

dir="$out/rpm/$distro/x86_64"
[ ! -e "$dir" ] || [ -z "$(ls -A "$dir")" ] || fail "$dir is not empty"
mkdir -p "$dir"

verify_tmp="$(mktemp -d)"
trap 'rm -rf "$verify_tmp"' EXIT

# Sign the RPM in place in scratch space, then place it under a content-
# addressed directory so republishing never overwrites an immutable URL.
cp "$package" "$verify_tmp/$name"
# signing-key.sh already configures batch, loopback pinentry and passphrase-file
# in $GNUPGHOME/gpg.conf, so the distro's default RPM signing macro works on
# both RPM 4.x (openSUSE) and RPM 6.x (Fedora).
rpmsign \
  --define "_gpg_name $key" \
  --define "_gpg_path $GNUPGHOME" \
  --addsign "$verify_tmp/$name" >/dev/null

# Verify the RPM signature against the exported public key in an isolated RPM DB.
gpg --armor --export >"$verify_tmp/KEY.gpg" 2>/dev/null
mkdir -p "$verify_tmp/rpmdb"
rpmkeys --dbpath "$verify_tmp/rpmdb" --import "$verify_tmp/KEY.gpg"
sig_out="$(rpmkeys --dbpath "$verify_tmp/rpmdb" --checksig "$verify_tmp/$name")"
grep -q 'digests signatures OK' <<<"$sig_out" || fail "$name signature did not verify: $sig_out"

sha12="$(sha256sum "$verify_tmp/$name" | cut -c1-12)"
mkdir -p "$dir/packages/$sha12"
mv "$verify_tmp/$name" "$dir/packages/$sha12/$name"

createrepo_c --quiet --general-compress-type=gz "$dir"
gpg --quiet --armor --detach-sign --digest-algo SHA256 --local-user "$key" \
  --output "$dir/repodata/repomd.xml.asc" "$dir/repodata/repomd.xml"

[ -f "$dir/repodata/repomd.xml" ] && [ -f "$dir/repodata/repomd.xml.asc" ] || fail "repomd.xml or repomd.xml.asc is missing"
gpg --quiet --verify "$dir/repodata/repomd.xml.asc" "$dir/repodata/repomd.xml" 2>/dev/null || fail "repomd.xml.asc does not verify"
echo "$dir"
