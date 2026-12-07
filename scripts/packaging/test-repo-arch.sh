#!/usr/bin/env bash
# The signed pacman repository proves itself with a throwaway key and a
# stub package, never the release key or the bucket (ADR 0113):
# signing-key.sh imports a passphrase-protected key and refuses another
# fingerprint or one about to expire; repo-arch.sh signs the package and
# the database, leaves real files where repo-add made symlinks and embeds
# the package signature; repo-upload.sh --dry-run checks the published key
# and every signature, refuses a tree signed by another key, and orders the
# uploads packages first, databases last.
#
# Usage: scripts/packaging/test-repo-arch.sh
# Skips (exit 0) without repo-add or gpg, which only an Arch machine has.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scripts="$root/scripts/packaging"
for tool in repo-add gpg zstd; do
  command -v "$tool" >/dev/null || { echo "test-repo-arch: skipped, $tool is not installed"; exit 0; }
done
work="$(mktemp -d)"
cleanup() {
  for home in "$work"/*/; do gpgconf --homedir "$home" --kill all 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "test-repo-arch: $1" >&2; exit 1; }

# A throwaway release key: a certify-only master with a signing subkey, as
# the real one is, protected by a passphrase. $1 names it, $2 its expiry.
make_key() {
  local home="$work/maker-$1"
  mkdir -m 700 "$home"
  GNUPGHOME="$home" gpg --batch --quiet --pinentry-mode loopback --passphrase "pw-$1" \
    --quick-generate-key "Dettivo Test $1 <test@example.invalid>" ed25519 cert never 2>/dev/null
  local fpr
  fpr="$(GNUPGHOME="$home" gpg --with-colons --list-keys 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
  GNUPGHOME="$home" gpg --batch --quiet --pinentry-mode loopback --passphrase "pw-$1" \
    --quick-add-key "$fpr" ed25519 sign "$2" 2>/dev/null
  echo "$fpr"
}
export_secret() {
  GNUPGHOME="$work/maker-$1" gpg --batch --pinentry-mode loopback --passphrase "pw-$1" --armor --export-secret-keys 2>/dev/null
}
fpr="$(make_key good 2y)"
other="$(make_key other 2y)"
short="$(make_key short 10d)"

# --- signing-key.sh
import() { # import <name> <expected fingerprint> <home>
  GPG_PRIVATE_KEY="$(export_secret "$1")" GPG_PASSPHRASE="pw-$1" DETTIVO_SIGNING_FINGERPRINT="$2" \
    "$scripts/signing-key.sh" "$3" 2>/dev/null
}
[ "$(import good "$fpr" "$work/sign")" = "$fpr" ] || fail "the release key must import and print its fingerprint"
import other "$fpr" "$work/wrong" >/dev/null && fail "another key must be refused"
import short "$short" "$work/short" >/dev/null && fail "a signing key with 10 days left must be refused"
GPG_PRIVATE_KEY="$(export_secret good)" GPG_PASSPHRASE=wrong DETTIVO_SIGNING_FINGERPRINT="$fpr" \
  "$scripts/signing-key.sh" "$work/badpass" >/dev/null 2>&1 && fail "a wrong passphrase must be refused"
import good "$fpr" "$work/sign" >/dev/null && fail "a used GnuPG home must be refused"

# --- repo-arch.sh, over a stub package repo-add accepts
pkgdir="$work/pkg"
mkdir -p "$pkgdir/usr/share/doc/dettivo"
printf 'stub\n' >>"$pkgdir/usr/share/doc/dettivo/README"
printf '%s\n' "pkgname = dettivo-bin" "pkgbase = dettivo-bin" "pkgver = 0.0.1-1" "pkgdesc = stub" \
  "url = https://example.invalid" "builddate = 0" "packager = test" "size = 5" "arch = x86_64" \
  "license = GPL-3.0-or-later" >>"$pkgdir/.PKGINFO"
package="$work/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst"
tar --zstd -C "$pkgdir" -cf "$package" .PKGINFO usr
export GNUPGHOME="$work/sign"
dir="$(DETTIVO_SIGNING_FINGERPRINT="$fpr" "$scripts/repo-arch.sh" "$package" "$work/tree")"
[ "$dir" = "$work/tree/arch/x86_64" ] || fail "repo-arch must print the repository directory, not $dir"
for file in dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst dettivo.db dettivo.db.tar.zst dettivo.files dettivo.files.tar.zst; do
  [ -f "$dir/$file" ] && [ ! -L "$dir/$file" ] || fail "$file must be a real file"
  [ -f "$dir/$file.sig" ] && [ ! -L "$dir/$file.sig" ] || fail "$file.sig must be a real file"
  gpg --quiet --verify "$dir/$file.sig" "$dir/$file" 2>/dev/null || fail "$file.sig must verify"
done
tar -xOf "$dir/dettivo.db" --wildcards '*/desc' | grep -qx 'dettivo-bin' || fail "the database must list dettivo-bin"
DETTIVO_SIGNING_FINGERPRINT="$fpr" "$scripts/repo-arch.sh" "$package" "$work/tree" >/dev/null 2>&1 &&
  fail "a non-empty repository directory must be refused"
cp "$package" "$work/dettivo-bin-debug-0.0.1-1-x86_64.pkg.tar.zst"
DETTIVO_SIGNING_FINGERPRINT="$fpr" "$scripts/repo-arch.sh" "$work/dettivo-bin-debug-0.0.1-1-x86_64.pkg.tar.zst" "$work/debug" >/dev/null 2>&1 &&
  fail "a debug package must be refused"
unset GNUPGHOME

# --- pacman itself takes the repository with SigLevel = Required
# DatabaseRequired: it syncs the signed database and downloads the package
# past its signature check, and refuses a database changed after signing.
# fakeroot lets it run under a private root, database and keyring.
if command -v fakeroot >/dev/null && command -v pacman >/dev/null; then
  mkdir -m 700 "$work/pacgpg"
  GNUPGHOME="$work/maker-good" gpg --armor --export 2>/dev/null | GNUPGHOME="$work/pacgpg" gpg --batch --quiet --import 2>/dev/null
  echo "$fpr:6:" | GNUPGHOME="$work/pacgpg" gpg --batch --quiet --import-ownertrust 2>/dev/null
  mkdir -p "$work/root/var/lib/pacman" "$work/cache"
  # shellcheck disable=SC2016 # $arch is pacman's, not the shell's
  printf '[options]\nArchitecture = x86_64\nSigLevel = Required DatabaseRequired\nGPGDir = %s\nCacheDir = %s\nDBPath = %s\n\n[dettivo]\nServer = file://%s/tree/arch/$arch\n' \
    "$work/pacgpg" "$work/cache" "$work/root/var/lib/pacman" "$work" >>"$work/pacman.conf"
  pac() { fakeroot pacman --config "$work/pacman.conf" --root "$work/root" --noconfirm "$@" >/dev/null 2>&1; }
  pac -Sy || fail "pacman must sync the signed database"
  pac -Sw dettivo-bin || fail "pacman must download dettivo-bin past its signature check"
  [ -f "$work/cache/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst" ] || fail "pacman must have downloaded the package"
  cp -a "$work/tree" "$work/tampered"
  printf 'x' >>"$work/tampered/arch/x86_64/dettivo.db"
  sed -i "s|$work/tree/|$work/tampered/|" "$work/pacman.conf"
  rm -rf "$work/root/var/lib/pacman/sync"
  pac -Sy && fail "pacman must refuse a database changed after signing"
  gpgconf --homedir "$work/pacgpg" --kill all 2>/dev/null || true
else
  echo "test-repo-arch: the pacman sync is skipped, fakeroot or pacman is not installed"
fi

# --- repo-upload.sh --dry-run, against a published key served from a file
publish() { # publish <key name>: KEY.gpg as the base serves it
  mkdir -p "$work/base-$1"
  GNUPGHOME="$work/maker-$1" gpg --armor --export >"$work/base-$1/KEY.gpg" 2>/dev/null
  echo "file://$work/base-$1"
}
printf '#!/bin/sh\n' >>"$work/tree/install.sh"
plan="$(DETTIVO_PKG_BASE="$(publish good)" DETTIVO_SIGNING_FINGERPRINT="$fpr" "$scripts/repo-upload.sh" --dry-run "$work/tree")" ||
  fail "a dry run over a tree the published key signed must pass"
order="$(printf '%s\n' "$plan" | sed -n 's/^upload \([^ ]*\) .*/\1/p')"
[ "$(printf '%s\n' "$order" | head -n 2 | tr '\n' ' ')" = "arch/x86_64/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst arch/x86_64/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst.sig " ] ||
  fail "the package and its signature must go first: $order"
[ "$(printf '%s\n' "$order" | tail -n 2 | head -n 1)" = arch/x86_64/dettivo.db ] || fail "the database must go last before install.sh: $order"
[ "$(printf '%s\n' "$order" | tail -n 1)" = install.sh ] || fail "install.sh must go up with the tree: $order"
printf '%s\n' "$plan" | grep -q 'dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst (public, max-age=31536000, immutable)' || fail "packages must be immutable"
printf '%s\n' "$plan" | grep -q 'arch/x86_64/dettivo.db (no-cache)' || fail "the database must be no-cache"
printf '%s\n' "$plan" | grep -q 'KEY.gpg' && fail "KEY.gpg must never be uploaded"
DETTIVO_PKG_BASE="$(publish other)" DETTIVO_SIGNING_FINGERPRINT="$fpr" "$scripts/repo-upload.sh" --dry-run "$work/tree" >/dev/null 2>&1 &&
  fail "a published key that is not the release key must stop the upload"
DETTIVO_PKG_BASE="$(publish other)" DETTIVO_SIGNING_FINGERPRINT="$other" "$scripts/repo-upload.sh" --dry-run "$work/tree" >/dev/null 2>&1 &&
  fail "a tree the published key did not sign must stop the upload"

echo "test-repo-arch: ok"
