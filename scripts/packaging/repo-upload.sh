#!/usr/bin/env bash
# Publish a repository tree to the package bucket behind
# https://pkg.dettivo.dev (Cloudflare R2, ADR 0113), so a client never sees
# a database that names a file not yet there. First the public key at
# <base>/KEY.gpg must be the release key, and every signature in the tree
# must verify against it; nothing is uploaded otherwise. Then the packages
# and their signatures go up, immutable, then the files databases, then
# the package databases last, marked no-cache, then the tree's install.sh
# when it has one. KEY.gpg itself is never written. Afterwards the public
# database is read back and compared with the one uploaded.
#
# Usage: scripts/packaging/repo-upload.sh [--dry-run] <tree>
#   <tree> holds arch/x86_64/ from scripts/packaging/repo-arch.sh and
#   optionally install.sh. --dry-run checks the key and the signatures and
#   prints the uploads in order without sending any.
# Environment: R2_ENDPOINT, R2_ACCESS_KEY_ID and R2_SECRET_ACCESS_KEY (the
# GitHub secrets); DETTIVO_PKG_BUCKET (default dettivo-packages);
# DETTIVO_PKG_BASE (default https://pkg.dettivo.dev); and
# DETTIVO_SIGNING_FINGERPRINT as for scripts/packaging/signing-key.sh.
set -euo pipefail

dry_run=0
if [ "${1:-}" = --dry-run ]; then dry_run=1; shift; fi
tree="${1:?usage: repo-upload.sh [--dry-run] <tree>}"
bucket="${DETTIVO_PKG_BUCKET:-dettivo-packages}"
base="${DETTIVO_PKG_BASE:-https://pkg.dettivo.dev}"
expected="${DETTIVO_SIGNING_FINGERPRINT:-1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB}"
fail() { echo "repo-upload: $1" >&2; exit 1; }
[ -d "$tree/arch/x86_64" ] || fail "$tree/arch/x86_64 is missing; run scripts/packaging/repo-arch.sh"
if [ "$dry_run" = 0 ]; then
  for var in R2_ENDPOINT R2_ACCESS_KEY_ID R2_SECRET_ACCESS_KEY; do
    [ -n "${!var:-}" ] || fail "$var is not set; see docs/RELEASING.md"
  done
  command -v aws >/dev/null || fail "the aws CLI is not installed"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/gnupg"
export GNUPGHOME="$work/gnupg"
curl -fsSL --retry 3 -o "$work/KEY.gpg" "$base/KEY.gpg" || fail "$base/KEY.gpg did not download"
published="$(gpg --with-colons --show-keys "$work/KEY.gpg" 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
[ "$published" = "$expected" ] || fail "$base/KEY.gpg is ${published:-not a key}, not the release key $expected"
gpg --quiet --import "$work/KEY.gpg" 2>/dev/null
sigs=0
while IFS= read -r sig; do
  gpg --quiet --verify "$sig" "${sig%.sig}" 2>/dev/null || fail "${sig#"$tree"/} does not verify against $base/KEY.gpg"
  sigs=$((sigs + 1))
done < <(find "$tree" -name '*.sig' | sort)
[ "$sigs" -gt 0 ] || fail "$tree carries no signatures"

immutable="public, max-age=31536000, immutable"
fresh="no-cache"
put() { # put <file> <key> <cache-control> <content-type>
  echo "upload ${2} (${3})"
  [ "$dry_run" = 1 ] && return 0
  AWS_ACCESS_KEY_ID="$R2_ACCESS_KEY_ID" AWS_SECRET_ACCESS_KEY="$R2_SECRET_ACCESS_KEY" AWS_DEFAULT_REGION=auto \
    aws s3 cp --quiet --endpoint-url "$R2_ENDPOINT" --cache-control "$3" --content-type "$4" "$1" "s3://$bucket/$2"
}
arch="$tree/arch/x86_64"
for file in "$arch"/*.pkg.tar.zst "$arch"/*.pkg.tar.zst.sig; do
  [ -f "$file" ] && put "$file" "arch/x86_64/$(basename "$file")" "$immutable" application/octet-stream
done
for db in dettivo.files dettivo.files.tar.zst dettivo.db dettivo.db.tar.zst; do
  for file in "$arch/$db" "$arch/$db.sig"; do
    [ -f "$file" ] || fail "${file#"$tree"/} is missing"
  done
done
for db in dettivo.files dettivo.files.tar.zst dettivo.db.tar.zst dettivo.db; do
  put "$arch/$db.sig" "arch/x86_64/$db.sig" "$fresh" application/octet-stream
  put "$arch/$db" "arch/x86_64/$db" "$fresh" application/octet-stream
done
if [ -f "$tree/install.sh" ]; then
  put "$tree/install.sh" install.sh "$fresh" "text/x-shellscript; charset=utf-8"
fi
[ "$dry_run" = 1 ] && exit 0

# The public database is the one just uploaded, and it verifies.
for attempt in 1 2 3 4 5; do
  curl -fsSL -H 'Cache-Control: no-cache' -o "$work/dettivo.db" "$base/arch/x86_64/dettivo.db" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/dettivo.db.sig" "$base/arch/x86_64/dettivo.db.sig" &&
    cmp -s "$work/dettivo.db" "$arch/dettivo.db" &&
    gpg --quiet --verify "$work/dettivo.db.sig" "$work/dettivo.db" 2>/dev/null && {
    echo "repo-upload: $base/arch/x86_64/dettivo.db is the uploaded database and verifies"
    exit 0
  }
  sleep $((attempt * 5))
done
fail "$base/arch/x86_64/dettivo.db does not match the upload or does not verify"
