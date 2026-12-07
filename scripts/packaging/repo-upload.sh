#!/usr/bin/env bash
# Publish the pacman repository tree to the package bucket behind
# https://pkg.dettivo.dev (Cloudflare R2, ADR 0113). Before the first write:
# the tree must hold exactly the release package, the databases and a
# signature for each; <base>/KEY.gpg must hold one key, the release key;
# every signature must verify and name the release key as its primary;
# and the package must not be older than the one the live database lists
# (DETTIVO_ALLOW_DOWNGRADE=1 publishes an older one on purpose). Then the
# package and its signature go up, immutable, and the databases after
# them, no-cache, each signature beside its database. If the job stops
# while the databases are going up, the live ones it saved first are put
# back, so the repository never stays with a database and a signature
# from different releases. KEY.gpg is never written. Afterwards the public
# database is read back and compared with the one uploaded.
#
# Usage: scripts/packaging/repo-upload.sh [--dry-run] <tree>
#   <tree> holds arch/x86_64/ from scripts/packaging/repo-arch.sh and
#   nothing else. --dry-run makes every check and prints the uploads in
#   order without sending any.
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
if [ "$dry_run" = 0 ]; then
  for var in R2_ENDPOINT R2_ACCESS_KEY_ID R2_SECRET_ACCESS_KEY; do
    [ -n "${!var:-}" ] || fail "$var is not set; see docs/RELEASING.md"
  done
  command -v aws >/dev/null || fail "the aws CLI is not installed"
fi
command -v vercmp >/dev/null || fail "vercmp is not installed (pacman -S pacman)"

# --- exactly the files a release publishes
arch="$tree/arch/x86_64"
[ -d "$arch" ] || fail "$arch is missing; run scripts/packaging/repo-arch.sh"
mapfile -t packages < <(find "$arch" -maxdepth 1 -name 'dettivo-bin-*-x86_64.pkg.tar.zst' -printf '%f\n')
[ "${#packages[@]}" = 1 ] || fail "$arch must hold exactly one dettivo-bin package, not ${#packages[@]}"
package="${packages[0]}"
databases=(dettivo.files dettivo.files.tar.zst dettivo.db.tar.zst dettivo.db)
wanted=("$package" "$package.sig")
for db in "${databases[@]}"; do wanted+=("$db" "$db.sig"); done
for file in "${wanted[@]}"; do
  [ -f "$arch/$file" ] && [ ! -L "$arch/$file" ] || fail "arch/x86_64/$file is missing or not a regular file"
done
while IFS= read -r found; do
  printf '%s\n' "${wanted[@]}" | grep -qxF "$found" || fail "unexpected file in the tree: ${found#./}"
done < <(cd "$tree" && find . -mindepth 1 ! -type d -printf '%P\n' | sed -e 's|^arch/x86_64/\([^/]*\)$|\1|;t' -e 's|^|/|')

work="$(mktemp -d)"
meta_started=0
meta_done=0
# Both run from the EXIT trap; restore is redefined once there is
# something to put back.
# shellcheck disable=SC2329
restore() { :; }
# shellcheck disable=SC2329
cleanup() {
  if [ "$meta_started" = 1 ] && [ "$meta_done" = 0 ]; then restore; fi
  gpgconf --homedir "$work/gnupg" --kill all 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# --- the published key: one key, the release key
mkdir -m 700 "$work/gnupg"
export GNUPGHOME="$work/gnupg"
curl -fsSL --retry 3 -o "$work/KEY.gpg" "$base/KEY.gpg" || fail "$base/KEY.gpg did not download"
listing="$(gpg --with-colons --show-keys "$work/KEY.gpg" 2>/dev/null || true)"
keys="$(printf '%s\n' "$listing" | grep -c '^pub:' || true)"
published="$(printf '%s\n' "$listing" | awk -F: '$1 == "fpr" { print $10; exit }')"
[ "$keys" = 1 ] || fail "$base/KEY.gpg holds $keys keys, not just the release key"
[ "$published" = "$expected" ] || fail "$base/KEY.gpg is ${published:-not a key}, not the release key $expected"
gpg --quiet --import "$work/KEY.gpg" 2>/dev/null

# --- every signature is the release key's
for file in "$package" "${databases[@]}"; do
  primary="$(gpg --status-fd 1 --verify "$arch/$file.sig" "$arch/$file" 2>/dev/null | awk '$2 == "VALIDSIG" { print $12; exit }')"
  [ "$primary" = "$expected" ] || fail "arch/x86_64/$file.sig is not a valid signature by the release key"
done

# --- not older than the live release
version() { tar -xOf "$1" --wildcards '*/desc' 2>/dev/null | awk 'found { print; exit } $0 == "%VERSION%" { found = 1 }'; }
new="$(version "$arch/dettivo.db")"
[ -n "$new" ] || fail "arch/x86_64/dettivo.db lists no version"
live=""
if curl -fsSL -o "$work/live.db" "$base/arch/x86_64/dettivo.db" 2>/dev/null; then
  live="$(version "$work/live.db")"
  [ -n "$live" ] || fail "the live $base/arch/x86_64/dettivo.db lists no version"
else
  # Only "not there" means nothing is published yet; any other failure
  # stops the publish rather than skip the check.
  code="$(curl -sS -o /dev/null -w '%{http_code}' "$base/arch/x86_64/dettivo.db" 2>/dev/null || true)"
  case "$base:$code" in
    *:404 | file://*) ;;
    *) fail "$base/arch/x86_64/dettivo.db could not be read (HTTP ${code:-none})" ;;
  esac
fi
if [ -n "$live" ] && [ "$(vercmp "$new" "$live")" -lt 0 ] && [ "${DETTIVO_ALLOW_DOWNGRADE:-}" != 1 ]; then
  fail "dettivo-bin $new is older than the published $live; set DETTIVO_ALLOW_DOWNGRADE=1 to publish it anyway"
fi
echo "repo-upload: dettivo-bin ${live:-(none)} -> $new"

# --- the uploads
immutable="public, max-age=31536000, immutable"
fresh="no-cache"
s3() { AWS_ACCESS_KEY_ID="$R2_ACCESS_KEY_ID" AWS_SECRET_ACCESS_KEY="$R2_SECRET_ACCESS_KEY" AWS_DEFAULT_REGION=auto aws "$@"; }
put() { # put <file> <key> <cache-control>
  echo "upload $2 ($3)"
  [ "$dry_run" = 1 ] && return 0
  s3 s3 cp --quiet --endpoint-url "$R2_ENDPOINT" --cache-control "$3" --content-type application/octet-stream "$1" "s3://$bucket/$2"
}
put "$arch/$package" "arch/x86_64/$package" "$immutable"
put "$arch/$package.sig" "arch/x86_64/$package.sig" "$immutable"
if [ "$dry_run" = 0 ]; then
  # The live databases, to put back if the job stops half way.
  mkdir "$work/previous"
  for db in "${databases[@]}"; do
    for file in "$db" "$db.sig"; do
      curl -fsSL -o "$work/previous/$file" "$base/arch/x86_64/$file" 2>/dev/null || rm -f "$work/previous/$file"
    done
  done
  # shellcheck disable=SC2329
  restore() {
    echo "repo-upload: the databases did not all go up; putting the previous ones back" >&2
    for db in "${databases[@]}"; do
      for file in "$db.sig" "$db"; do
        if [ -f "$work/previous/$file" ]; then
          put "$work/previous/$file" "arch/x86_64/$file" "$fresh" || true
        else
          s3 s3 rm --quiet --endpoint-url "$R2_ENDPOINT" "s3://$bucket/arch/x86_64/$file" || true
        fi
      done
    done
  }
fi
meta_started=1
for db in "${databases[@]}"; do
  put "$arch/$db.sig" "arch/x86_64/$db.sig" "$fresh"
  put "$arch/$db" "arch/x86_64/$db" "$fresh"
done
meta_done=1
[ "$dry_run" = 1 ] && exit 0

# --- the public database is the one just uploaded, and it verifies
for attempt in 1 2 3 4 5; do
  curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.db" "$base/arch/x86_64/dettivo.db" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.db.sig" "$base/arch/x86_64/dettivo.db.sig" &&
    cmp -s "$work/check.db" "$arch/dettivo.db" &&
    gpg --quiet --verify "$work/check.db.sig" "$work/check.db" 2>/dev/null && {
    echo "repo-upload: $base/arch/x86_64/dettivo.db lists dettivo-bin $new and verifies"
    exit 0
  }
  sleep $((attempt * 5))
done
fail "$base/arch/x86_64/dettivo.db does not match the upload or does not verify"
