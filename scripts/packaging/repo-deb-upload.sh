#!/usr/bin/env bash
# Publish one signed APT repository tree to the package bucket behind
# https://pkg.dettivo.dev/deb/<distro>/ (Cloudflare R2, ADR 0113).
# Mirrors scripts/packaging/repo-upload.sh: validates tree allowlist, live
# KEY.gpg, Release.gpg/InRelease signatures, checksums, downgrade guard,
# uploads .deb immutable first and APT metadata no-cache last with live
# snapshot rollback on failure, then reads back and verifies InRelease.
#
# Usage: scripts/packaging/repo-deb-upload.sh [--dry-run] <debian-13|ubuntu-26.04> <tree>
set -euo pipefail

dry_run=0
if [ "${1:-}" = --dry-run ]; then dry_run=1; shift; fi
distro="${1:?usage: repo-deb-upload.sh [--dry-run] <debian-13|ubuntu-26.04> <tree>}"
tree="${2:?usage: repo-deb-upload.sh [--dry-run] <debian-13|ubuntu-26.04> <tree>}"

case "$distro" in
  debian-13) suite="trixie" ;;
  ubuntu-26.04) suite="resolute" ;;
  *) echo "repo-deb-upload: distro must be debian-13 or ubuntu-26.04" >&2; exit 1 ;;
esac

bucket="${DETTIVO_PKG_BUCKET:-dettivo-packages}"
base="${DETTIVO_PKG_BASE:-https://pkg.dettivo.dev}"
expected="${DETTIVO_SIGNING_FINGERPRINT:-1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB}"
fail() { echo "repo-deb-upload: $1" >&2; exit 1; }

scripts_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/packaging/repo-r2.sh
source "$scripts_dir/repo-r2.sh"

r2_require_creds "$dry_run"
for tool in curl gpg dpkg sha256sum; do
  command -v "$tool" >/dev/null || fail "$tool is not installed"
done

prefix="deb/$distro"
root_dir="$tree/$prefix"
pool_rel="pool/main/d/dettivo"
bin_rel="dists/$suite/main/binary-amd64"
dist_rel="dists/$suite"
[ -d "$root_dir/$pool_rel" ] || fail "$root_dir/$pool_rel is missing; run scripts/packaging/repo-deb.sh"

mapfile -t packages < <(find "$root_dir/$pool_rel" -maxdepth 1 -name "dettivo_*-1~${suite}_amd64.deb" -printf '%f\n')
[ "${#packages[@]}" = 1 ] || fail "$root_dir/$pool_rel must hold exactly one dettivo .deb, not ${#packages[@]}"
package="${packages[0]}"

pkg_rel="$pool_rel/$package"
meta_files=(
  "$bin_rel/Packages"
  "$bin_rel/Packages.gz"
  "$dist_rel/Release"
  "$dist_rel/Release.gpg"
  "$dist_rel/InRelease"
)
wanted=("$pkg_rel" "${meta_files[@]}")
for rel in "${wanted[@]}"; do
  [ -f "$root_dir/$rel" ] && [ ! -L "$root_dir/$rel" ] || fail "$prefix/$rel is missing or not a regular file"
done
while IFS= read -r found; do
  printf '%s\n' "${wanted[@]}" | grep -qxF "$found" || fail "unexpected file in the tree: $found"
done < <(cd "$tree" && find . -mindepth 1 ! -type d -printf '%P\n' | sed -e "s|^$prefix/\(.*\)$|\1|;t" -e 's|^|/|')

work="$(mktemp -d)"
meta_started=0
meta_done=0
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

mkdir -m 700 "$work/gnupg"
export GNUPGHOME="$work/gnupg"
r2_verify_published_key "$base" "$expected" "$work"

# Verify both signatures and the hash chain Release -> Packages -> .deb.
r2_signed_by_release "$expected" "$root_dir/$dist_rel/Release.gpg" "$root_dir/$dist_rel/Release" ||
  fail "$prefix/$dist_rel/Release.gpg is not a good signature by the release key"
r2_signed_by_release "$expected" "$root_dir/$dist_rel/InRelease" ||
  fail "$prefix/$dist_rel/InRelease is not a good signature by the release key"

deb_sha="$(sha256sum "$root_dir/$pkg_rel" | awk '{ print $1 }')"
grep -qx "SHA256: $deb_sha" "$root_dir/$bin_rel/Packages" || fail "Packages SHA256 does not match $package"
for idx in "main/binary-amd64/Packages" "main/binary-amd64/Packages.gz"; do
  idx_sha="$(sha256sum "$root_dir/$dist_rel/$idx" | awk '{ print $1 }')"
  grep -qE "^ $idx_sha +[0-9]+ $idx$" "$root_dir/$dist_rel/Release" || fail "Release SHA256 does not match $idx"
done

# Snapshot live metadata before any write for downgrade check and rollback.
for rel in "${meta_files[@]}"; do
  r2_fetch_live "$base" "$prefix/$rel" "$work/previous/$rel" || true
done

pkg_version() { awk '$1 == "Version:" { print $2; exit }' "$1"; }
new="$(pkg_version "$root_dir/$bin_rel/Packages")"
[ -n "$new" ] || fail "$prefix/$bin_rel/Packages lists no Version"
live=""
if [ -f "$work/previous/$bin_rel/Packages" ]; then
  live="$(pkg_version "$work/previous/$bin_rel/Packages")"
  [ -n "$live" ] || fail "live $base/$prefix/$bin_rel/Packages lists no Version"
fi
if [ -n "$live" ] && dpkg --compare-versions "$new" lt "$live" && [ "${DETTIVO_ALLOW_DOWNGRADE:-}" != 1 ]; then
  fail "dettivo $new is older than published $live; set DETTIVO_ALLOW_DOWNGRADE=1 to publish it anyway"
fi
echo "repo-deb-upload: $distro dettivo ${live:-(none)} -> $new"

immutable="public, max-age=31536000, immutable"
fresh="no-cache"

r2_put "$dry_run" "$bucket" "$root_dir/$pkg_rel" "$prefix/$pkg_rel" "$immutable" "application/vnd.debian.binary-package"

if [ "$dry_run" = 0 ]; then
  # shellcheck disable=SC2329
  restore() {
    echo "repo-deb-upload: APT metadata upload did not finish; restoring previous metadata" >&2
    local failed=0 rel
    for rel in "${meta_files[@]}"; do
      if [ -f "$work/previous/$rel" ]; then
        r2_put 0 "$bucket" "$work/previous/$rel" "$prefix/$rel" "$fresh" || failed=1
      else
        r2_rm "$bucket" "$prefix/$rel" || failed=1
      fi
    done
    if [ "$failed" = 1 ]; then
      echo "repo-deb-upload: restoring previous metadata failed too; publish a release again now" >&2
    fi
  }
fi

meta_started=1
for rel in "${meta_files[@]}"; do
  ctype="application/octet-stream"
  case "$rel" in
    *.gz) ctype="application/gzip" ;;
    */Packages|*/Release|*/Release.gpg|*/InRelease) ctype="text/plain; charset=utf-8" ;;
  esac
  r2_put "$dry_run" "$bucket" "$root_dir/$rel" "$prefix/$rel" "$fresh" "$ctype"
done
meta_done=1
[ "$dry_run" = 1 ] && exit 0

for attempt in 1 2 3 4 5; do
  curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.InRelease" "$base/$prefix/$dist_rel/InRelease" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.Release" "$base/$prefix/$dist_rel/Release" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.Release.gpg" "$base/$prefix/$dist_rel/Release.gpg" &&
    cmp -s "$work/check.InRelease" "$root_dir/$dist_rel/InRelease" &&
    cmp -s "$work/check.Release" "$root_dir/$dist_rel/Release" &&
    cmp -s "$work/check.Release.gpg" "$root_dir/$dist_rel/Release.gpg" &&
    r2_signed_by_release "$expected" "$work/check.InRelease" &&
    r2_signed_by_release "$expected" "$work/check.Release.gpg" "$work/check.Release" && {
    echo "repo-deb-upload: $base/$prefix/$dist_rel/InRelease lists dettivo $new and verifies"
    exit 0
  }
  sleep $((attempt * 5))
done
fail "$base/$prefix/$dist_rel/InRelease does not match the upload or does not verify"
