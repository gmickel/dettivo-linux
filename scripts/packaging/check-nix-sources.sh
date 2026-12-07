#!/usr/bin/env bash
# Keep nix/sources.json in step with the downloads the -sys build scripts
# pin. The flake fetches every entry ahead of the build and hands them over
# as DETTIVO_SOURCE_CACHE, because a Nix build has no network: a pin the
# list lacks would fail that build, and a stale entry would fetch the wrong
# file. Both ways round, every download checksum a CPU build of these
# crates verifies (a `SHA256: &str` constant or a `sha256:` field, unless
# the line before reads `#[cfg(feature = "cuda")]`) must be in the list,
# under its crate, and every entry must still be pinned there.
#
# sherpa-onnx's own CMake pins the archives under sherpa_onnx_downloads, so
# they change only with the sherpa-onnx source pin; the Nix build fails
# offline when they no longer match.
#
# Usage: scripts/packaging/check-nix-sources.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
crates=(parakeet-cpp-sys nemo-speech-cpp-sys sherpa-onnx-sys)
findings=0

pinned() { # pinned <crate>: the download checksums its build scripts verify
  awk '
    /(SHA256: &str = |sha256: )"[0-9a-f]{64}"/ && prev !~ /cfg\(feature = "cuda"\)/ {
      match($0, /[0-9a-f]{64}/); print substr($0, RSTART, RLENGTH)
    }
    { prev = $0 }
  ' "crates/$1"/*.rs | sort -u
}

for crate in "${crates[@]}"; do
  listed="$(jq -r --arg c "$crate" '.source_cache[] | select(.crate == $c) | .sha256' nix/sources.json | sort -u)"
  want="$(pinned "$crate")"
  while IFS= read -r sha; do
    [ -n "$sha" ] || continue
    grep -qx "$sha" <<<"$listed" || { echo "nix-sources: crates/$crate pins $sha, which nix/sources.json lacks" >&2; findings=$((findings + 1)); }
  done <<<"$want"
  while IFS= read -r sha; do
    [ -n "$sha" ] || continue
    grep -qx "$sha" <<<"$want" || { echo "nix-sources: nix/sources.json lists $sha under $crate, which no longer pins it" >&2; findings=$((findings + 1)); }
  done <<<"$listed"
done

stray="$(jq -r --arg crates "${crates[*]}" '.source_cache[] | select((.crate as $c | $crates | split(" ") | index($c)) | not) | .crate' nix/sources.json)"
[ -z "$stray" ] || { echo "nix-sources: nix/sources.json names crates this check does not know: $stray" >&2; findings=$((findings + 1)); }

[ "$findings" -eq 0 ] || exit 1
echo "nix-sources: ok"
