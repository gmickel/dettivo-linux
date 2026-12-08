#!/usr/bin/env bash
# Publish one signed APT repository tree to the package bucket behind
# https://pkg.dettivo.dev/deb/<distro>/ (Cloudflare R2, ADR 0113).
# Mirrors scripts/packaging/repo-upload.sh: validates tree allowlist, live
# KEY.gpg, Release.gpg/InRelease signatures (and proves InRelease body equals
# Release), checksums, authenticated live snapshot for downgrade guard and
# rollback, uploads .deb immutable first and APT metadata no-cache last, and
# only disables rollback after public read-back of Release, Release.gpg,
# InRelease, Packages(.gz) and .deb verifies.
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

mapfile -t packages < <(cd "$root_dir" && find "$pool_rel" -mindepth 2 -maxdepth 2 -name "dettivo_*-1.${suite}_amd64.deb" -printf '%p\n' 2>/dev/null)
[ "${#packages[@]}" = 1 ] || fail "$root_dir/$pool_rel must hold exactly one dettivo .deb, not ${#packages[@]}"
pkg_rel="${packages[0]}"
case "$pkg_rel" in
  "$pool_rel"/[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]/dettivo_*-1."${suite}"_amd64.deb) ;;
  *) fail "unexpected .deb path: $pkg_rel" ;;
esac
deb_sha12="$(sha256sum "$root_dir/$pkg_rel" | cut -c1-12)"
[ "${pkg_rel#"$pool_rel"/}" = "$deb_sha12/$(basename "$pkg_rel")" ] ||
  fail "$pkg_rel directory prefix does not match its SHA-256 ($deb_sha12)"
package="$(basename "$pkg_rel")"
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
wanted_list="$(printf '%s\n' "${wanted[@]}")"
while IFS= read -r found; do
  grep -qxF -- "$found" <<<"$wanted_list" || fail "unexpected file in the tree: $found"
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

# verify_apt_meta <base_dir> <label>: verify Release.gpg, InRelease (proving
# its clearsigned body equals Release) and Packages/Packages.gz SHA256 hashes.
verify_apt_meta() {
  local dir="$1" label="$2"
  local body="$work/inrelease-$label.body" idx idx_sha
  r2_signed_by_release "$expected" "$dir/$dist_rel/Release.gpg" "$dir/$dist_rel/Release" ||
    fail "$label $dist_rel/Release.gpg is not a good signature by the release key"
  r2_signed_by_release "$expected" "$dir/$dist_rel/InRelease" ||
    fail "$label $dist_rel/InRelease is not a good signature by the release key"
  gpg --quiet --output "$body" --decrypt "$dir/$dist_rel/InRelease" 2>/dev/null ||
    fail "$label $dist_rel/InRelease could not be decrypted"
  r2_same_file "$body" "$dir/$dist_rel/Release" ||
    fail "$label $dist_rel/InRelease body does not match Release"
  for idx in "main/binary-amd64/Packages" "main/binary-amd64/Packages.gz"; do
    idx_sha="$(sha256sum "$dir/$dist_rel/$idx" | awk '{ print $1 }')"
    grep -qE "^ $idx_sha +[0-9]+ $idx$" "$dir/$dist_rel/Release" ||
      fail "$label Release SHA256 does not match $idx"
  done
}

# Verify candidate signatures and full hash chain Release -> Packages -> .deb.
verify_apt_meta "$root_dir" "candidate"
deb_sha="$(sha256sum "$root_dir/$pkg_rel" | awk '{ print $1 }')"
grep -qx "SHA256: $deb_sha" "$root_dir/$bin_rel/Packages" || fail "Packages SHA256 does not match $package"

# Snapshot and authenticate live metadata before any write.
live_count=0
for rel in "${meta_files[@]}"; do
  if r2_fetch_live "$base" "$prefix/$rel" "$work/previous/$rel"; then
    live_count=$((live_count + 1))
  fi
done
if [ "$live_count" -ne 0 ] && [ "$live_count" -ne "${#meta_files[@]}" ]; then
  fail "live $base/$prefix metadata is incomplete ($live_count/${#meta_files[@]} files); refusing to continue"
fi

pkg_version() {
  awk '
    $1 == "Package:" { pkg = $2 }
    $1 == "Version:" && pkg == "dettivo" { print $2; exit }
  ' "$1"
}
new="$(pkg_version "$root_dir/$bin_rel/Packages")"
[ -n "$new" ] || fail "$prefix/$bin_rel/Packages lists no dettivo Version"
live=""
if [ "$live_count" -eq "${#meta_files[@]}" ]; then
  verify_apt_meta "$work/previous" "live"
  live="$(pkg_version "$work/previous/$bin_rel/Packages")"
  [ -n "$live" ] || fail "live $base/$prefix/$bin_rel/Packages lists no dettivo Version"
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
    echo "repo-deb-upload: APT metadata publish or verification failed; restoring previous metadata" >&2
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
if [ "$dry_run" = 1 ]; then
  meta_done=1
  exit 0
fi

# Verify public read-back (metadata, signatures and .deb) before disabling rollback.
for attempt in 1 2 3 4 5; do
  rm -rf "$work/readback"
  mkdir -p "$work/readback/$bin_rel" "$work/readback/$(dirname "$pkg_rel")"
  bust="rb-$(date +%s)-$$-$attempt"
  if curl -fsSL -H 'Cache-Control: no-cache' -o "$work/readback/$dist_rel/InRelease" "$(r2_public_url "$base" "$prefix/$dist_rel/InRelease" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/readback/$dist_rel/Release" "$(r2_public_url "$base" "$prefix/$dist_rel/Release" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/readback/$dist_rel/Release.gpg" "$(r2_public_url "$base" "$prefix/$dist_rel/Release.gpg" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/readback/$bin_rel/Packages" "$(r2_public_url "$base" "$prefix/$bin_rel/Packages" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/readback/$bin_rel/Packages.gz" "$(r2_public_url "$base" "$prefix/$bin_rel/Packages.gz" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/readback/$pkg_rel" "$(r2_public_url "$base" "$prefix/$pkg_rel" "$bust")" &&
    r2_same_file "$work/readback/$dist_rel/InRelease" "$root_dir/$dist_rel/InRelease" &&
    r2_same_file "$work/readback/$dist_rel/Release" "$root_dir/$dist_rel/Release" &&
    r2_same_file "$work/readback/$dist_rel/Release.gpg" "$root_dir/$dist_rel/Release.gpg" &&
    r2_same_file "$work/readback/$bin_rel/Packages" "$root_dir/$bin_rel/Packages" &&
    r2_same_file "$work/readback/$bin_rel/Packages.gz" "$root_dir/$bin_rel/Packages.gz" &&
    r2_same_file "$work/readback/$pkg_rel" "$root_dir/$pkg_rel" &&
    verify_apt_meta "$work/readback" "readback"; then
    meta_done=1
    echo "repo-deb-upload: $base/$prefix/$dist_rel/InRelease lists dettivo $new and verifies"
    exit 0
  fi
  sleep $((attempt * 5))
done
fail "$base/$prefix/$dist_rel/InRelease did not verify on public read-back"
