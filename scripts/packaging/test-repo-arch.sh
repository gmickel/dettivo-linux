#!/usr/bin/env bash
# The signed pacman repository proves itself with throwaway keys, stub
# packages and a stand-in bucket, never the release key or R2 (ADR 0113):
# - signing-key.sh imports a passphrase-protected key, refuses another
#   fingerprint, a signing key about to expire, a wrong passphrase and a
#   used home, and picks the signing subkey that lasts, never a newer one
#   about to expire;
# - repo-arch.sh signs the package and the databases with that subkey,
#   leaves real files where repo-add made symlinks, embeds the package
#   signature, and refuses a debug package or a used directory;
# - pacman itself syncs the repository and downloads the package under
#   SigLevel = Required DatabaseRequired, and refuses a tampered database;
# - repo-upload.sh refuses a tree with an extra file, a published key file
#   holding two keys or another key, a tree another key signed, and an
#   older release than the live one unless told to; it orders the uploads
#   package first, databases last; and against a stand-in aws that fails
#   on the database, it puts the previous database and signature back.
#
# Usage: scripts/packaging/test-repo-arch.sh
# Skips (exit 0) without repo-add, vercmp, gpg or zstd, which only an Arch
# machine has together.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scripts="$root/scripts/packaging"
for tool in repo-add vercmp gpg zstd; do
  command -v "$tool" >/dev/null || { echo "test-repo-arch: skipped, $tool is not installed"; exit 0; }
done
work="$(mktemp -d)"
cleanup() {
  for home in "$work"/*/; do gpgconf --homedir "$home" --kill all 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "test-repo-arch: $1" >&2; exit 1; }

# A throwaway release key: a certify-only master with signing subkeys, as
# the real one is, protected by a passphrase. make_key <name> <expiry...>
# adds one signing subkey per expiry, in order, and prints the master's
# fingerprint.
make_key() {
  local name="$1" home="$work/maker-$1" fpr expiry
  shift
  mkdir -m 700 "$home"
  GNUPGHOME="$home" gpg --batch --quiet --pinentry-mode loopback --passphrase "pw-$name" \
    --quick-generate-key "Dettivo Test $name <test@example.invalid>" ed25519 cert never 2>/dev/null
  fpr="$(GNUPGHOME="$home" gpg --with-colons --list-keys 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
  for expiry in "$@"; do
    GNUPGHOME="$home" gpg --batch --quiet --pinentry-mode loopback --passphrase "pw-$name" \
      --quick-add-key "$fpr" ed25519 sign "$expiry" 2>/dev/null
  done
  echo "$fpr"
}
subkeys() { # the signing subkeys' fingerprints, oldest first
  GNUPGHOME="$work/maker-$1" gpg --with-colons --list-keys 2>/dev/null |
    awk -F: '$1 == "sub" { sub_ = 1; next } $1 == "fpr" && sub_ { print $10; sub_ = 0 }'
}
export_secret() {
  GNUPGHOME="$work/maker-$1" gpg --batch --pinentry-mode loopback --passphrase "pw-$1" --armor --export-secret-keys 2>/dev/null
}
fpr="$(make_key good 2y)"
other="$(make_key other 2y)"
short="$(make_key short 10d)"
multi="$(make_key multi 2y 10d)"

# --- signing-key.sh
import() { # import <name> <expected fingerprint> <home>
  GPG_PRIVATE_KEY="$(export_secret "$1")" GPG_PASSPHRASE="pw-$1" DETTIVO_SIGNING_FINGERPRINT="$2" \
    "$scripts/signing-key.sh" "$3" 2>/dev/null
}
[ "$(import good "$fpr" "$work/sign")" = "$fpr" ] || fail "the release key must import and print its fingerprint"
[ "$(cat "$work/sign/signing-key")" = "$(subkeys good)!" ] || fail "signing-key must record the signing subkey with a !"
import other "$fpr" "$work/wrong" >/dev/null && fail "another key must be refused"
import short "$short" "$work/short" >/dev/null && fail "a signing key with 10 days left must be refused"
GPG_PRIVATE_KEY="$(export_secret good)" GPG_PASSPHRASE=wrong DETTIVO_SIGNING_FINGERPRINT="$fpr" \
  "$scripts/signing-key.sh" "$work/badpass" >/dev/null 2>&1 && fail "a wrong passphrase must be refused"
import good "$fpr" "$work/sign" >/dev/null && fail "a used GnuPG home must be refused"
import multi "$multi" "$work/multi" >/dev/null || fail "a key with a lasting signing subkey must import"
[ "$(cat "$work/multi/signing-key")" = "$(subkeys multi | head -n 1)!" ] ||
  fail "the subkey that lasts must be chosen over a newer one with 10 days left"

# --- repo-arch.sh, over stub packages repo-add accepts
stub() { # stub <version>: a dettivo-bin package, printed as its path
  local dir="$work/stub-$1"
  mkdir -p "$dir/usr/share/doc/dettivo"
  printf 'stub %s\n' "$1" >>"$dir/usr/share/doc/dettivo/README"
  printf '%s\n' "pkgname = dettivo-bin" "pkgbase = dettivo-bin" "pkgver = $1-1" "pkgdesc = stub" \
    "url = https://example.invalid" "builddate = 0" "packager = test" "size = 5" "arch = x86_64" \
    "license = GPL-3.0-or-later" >>"$dir/.PKGINFO"
  tar --zstd -C "$dir" -cf "$work/dettivo-bin-$1-1-x86_64.pkg.tar.zst" .PKGINFO usr
  echo "$work/dettivo-bin-$1-1-x86_64.pkg.tar.zst"
}
export GNUPGHOME="$work/sign"
dir="$("$scripts/repo-arch.sh" "$(stub 0.0.1)" "$work/tree")"
[ "$dir" = "$work/tree/arch/x86_64" ] || fail "repo-arch must print the repository directory, not $dir"
for file in dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst dettivo.db dettivo.db.tar.zst dettivo.files dettivo.files.tar.zst; do
  [ -f "$dir/$file" ] && [ ! -L "$dir/$file" ] || fail "$file must be a real file"
  [ -f "$dir/$file.sig" ] && [ ! -L "$dir/$file.sig" ] || fail "$file.sig must be a real file"
  signer="$(gpg --status-fd 1 --verify "$dir/$file.sig" "$dir/$file" 2>/dev/null | awk '$2 == "VALIDSIG" { print $3; exit }')"
  [ "$signer" = "$(subkeys good)" ] || fail "$file.sig must be made by the chosen subkey"
done
desc="$(tar -xOf "$dir/dettivo.db" --wildcards '*/desc')" || fail "could not read desc from $dir/dettivo.db"
grep -qx '%PGPSIG%' <<<"$desc" || fail "the database must carry the package signature"
"$scripts/repo-arch.sh" "$work/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst" "$work/tree" >/dev/null 2>&1 &&
  fail "a non-empty repository directory must be refused"
cp "$work/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst" "$work/dettivo-bin-debug-0.0.1-1-x86_64.pkg.tar.zst"
"$scripts/repo-arch.sh" "$work/dettivo-bin-debug-0.0.1-1-x86_64.pkg.tar.zst" "$work/debug" >/dev/null 2>&1 &&
  fail "a debug package must be refused"
"$scripts/repo-arch.sh" "$(stub 0.0.2)" "$work/tree-2" >/dev/null
"$scripts/repo-arch.sh" "$(stub 0.0.3)" "$work/tree-3" >/dev/null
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
  pac -Sw dettivo/dettivo-bin || fail "pacman must download dettivo-bin past its signature check"
  [ -f "$work/cache/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst" ] || fail "pacman must have downloaded the package"
  cp -a "$work/tree" "$work/tampered"
  printf 'x' >>"$work/tampered/arch/x86_64/dettivo.db"
  sed -i "s|$work/tree/|$work/tampered/|" "$work/pacman.conf"
  rm -rf "$work/root/var/lib/pacman/sync"
  pac -Sy && fail "pacman must refuse a database changed after signing"
else
  echo "test-repo-arch: the pacman sync is skipped, fakeroot or pacman is not installed"
fi

# --- repo-upload.sh checks, with the published key served from a file
publish() { # publish <dir> <key names...>: KEY.gpg as the base serves it
  local dir="$work/$1" name
  shift
  mkdir -p "$dir"
  for name in "$@"; do GNUPGHOME="$work/maker-$name" gpg --armor --export >>"$dir/KEY.gpg" 2>/dev/null; done
  echo "file://$dir"
}
upload() { # upload <base> <tree> [args...]
  local base="$1" tree="$2"
  shift 2
  DETTIVO_PKG_BASE="$base" DETTIVO_SIGNING_FINGERPRINT="$fpr" "$scripts/repo-upload.sh" "$@" "$tree"
}
good_base="$(publish base-good good)"
plan="$(upload "$good_base" "$work/tree" --dry-run)" || fail "a dry run over a tree the published key signed must pass"
order="$(printf '%s\n' "$plan" | sed -n 's/^upload \([^ ]*\) .*/\1/p' | tr '\n' ' ')"
[ "$order" = "arch/x86_64/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst arch/x86_64/dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst.sig arch/x86_64/dettivo.files.sig arch/x86_64/dettivo.files arch/x86_64/dettivo.files.tar.zst.sig arch/x86_64/dettivo.files.tar.zst arch/x86_64/dettivo.db.tar.zst.sig arch/x86_64/dettivo.db.tar.zst arch/x86_64/dettivo.db.sig arch/x86_64/dettivo.db " ] ||
  fail "the package must go first and the databases last: $order"
grep -q 'dettivo-bin-0.0.1-1-x86_64.pkg.tar.zst (public, max-age=31536000, immutable)' <<<"$plan" || fail "packages must be immutable"
grep -q 'arch/x86_64/dettivo.db (no-cache)' <<<"$plan" || fail "the database must be no-cache"
upload "$(publish base-other other)" "$work/tree" --dry-run >/dev/null 2>&1 &&
  fail "a published key that is not the release key must stop the upload"
upload "$(publish base-two good other)" "$work/tree" --dry-run >/dev/null 2>&1 &&
  fail "a published key file holding two keys must stop the upload"
DETTIVO_PKG_BASE="$(publish base-other2 other)" DETTIVO_SIGNING_FINGERPRINT="$other" \
  "$scripts/repo-upload.sh" --dry-run "$work/tree" >/dev/null 2>&1 && fail "a tree the published key did not sign must stop the upload"
cp -a "$work/tree" "$work/extra"
printf '#!/bin/sh\n' >>"$work/extra/install.sh"
upload "$good_base" "$work/extra" --dry-run >/dev/null 2>&1 && fail "a file outside the repository must stop the upload"
cp -a "$work/tree" "$work/unsigned"
cp "$work/dettivo-bin-0.0.2-1-x86_64.pkg.tar.zst" "$work/unsigned/arch/x86_64/"
upload "$good_base" "$work/unsigned" --dry-run >/dev/null 2>&1 && fail "a second, unsigned package must stop the upload"

# --- repo-upload.sh against a stand-in bucket: the file:// base serves
# what the stand-in aws writes, as pkg.dettivo.dev serves the bucket.
bucket="$work/bucket"
mkdir -p "$bucket" "$work/bin"
cp "$work/base-good/KEY.gpg" "$bucket/KEY.gpg"
cat >>"$work/bin/aws" <<'AWS'
#!/usr/bin/env bash
# aws s3 cp [options] <file> s3://<bucket>/<key> | aws s3 rm [options] s3://<bucket>/<key>
set -euo pipefail
# R2 rejects the CRC32 checksum headers aws CLI 2.23+ sends by default, so
# every call must turn them off as R2 asks.
if [ "${AWS_REQUEST_CHECKSUM_CALCULATION:-}" != when_required ] ||
  [ "${AWS_RESPONSE_CHECKSUM_VALIDATION:-}" != when_required ]; then
  echo "fake aws: called with checksum settings R2 rejects" >&2
  exit 1
fi
target="${*: -1}"
key="${target#s3://*/}"
if [ -n "${FAKE_FAIL:-}" ] && [ "$key" = "$FAKE_FAIL" ]; then
  echo "fake aws: refusing $key" >&2
  exit 1
fi
case "$2" in
  cp) mkdir -p "$(dirname "$FAKE_BUCKET/$key")"; cp "${@: -2:1}" "$FAKE_BUCKET/$key" ;;
  rm) rm -f "$FAKE_BUCKET/$key" ;;
esac
AWS
chmod +x "$work/bin/aws"
live() { # publish to the stand-in bucket
  # The checksum settings start empty, so only repo-upload.sh can set them.
  PATH="$work/bin:$PATH" FAKE_BUCKET="$bucket" R2_ENDPOINT=https://r2.invalid R2_ACCESS_KEY_ID=id R2_SECRET_ACCESS_KEY=secret \
    AWS_REQUEST_CHECKSUM_CALCULATION='' AWS_RESPONSE_CHECKSUM_VALIDATION='' upload "file://$bucket" "$@"
}
listed() { tar -xOf "$bucket/arch/x86_64/dettivo.db" --wildcards '*/desc' | awk 'f { print; exit } $0 == "%VERSION%" { f = 1 }'; }
GNUPGHOME="$work/maker-good" export GNUPGHOME
live "$work/tree-2" >/dev/null 2>&1 || fail "a first publish must pass"
[ "$(listed)" = 0.0.2-1 ] || fail "the bucket must list 0.0.2 after the first publish"
live "$work/tree" >/dev/null 2>&1 && fail "publishing 0.0.1 over 0.0.2 must be refused"
DETTIVO_ALLOW_DOWNGRADE=1 live "$work/tree" --dry-run >/dev/null 2>&1 || fail "DETTIVO_ALLOW_DOWNGRADE=1 must allow an older release"
FAKE_FAIL=arch/x86_64/dettivo.db live "$work/tree-3" >/dev/null 2>&1 && fail "a failed database upload must fail the publish"
[ "$(listed)" = 0.0.2-1 ] || fail "a failed publish must leave 0.0.2 listed"
gpg --quiet --verify "$bucket/arch/x86_64/dettivo.db.sig" "$bucket/arch/x86_64/dettivo.db" 2>/dev/null ||
  fail "a failed publish must put back the signature that matches the live database"
live "$work/tree-3" >/dev/null 2>&1 || fail "a publish of 0.0.3 must pass"
[ "$(listed)" = 0.0.3-1 ] || fail "the bucket must list 0.0.3"
cmp -s "$bucket/KEY.gpg" "$work/base-good/KEY.gpg" || fail "KEY.gpg must never be written"
unset GNUPGHOME

echo "test-repo-arch: ok"
