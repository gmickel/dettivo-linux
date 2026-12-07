#!/usr/bin/env bash
# The signed APT repository proves itself with throwaway keys, stub .deb
# packages and a stand-in bucket, never the release key or R2 (ADR 0113):
# - repo-deb.sh builds pool/, Packages, Packages.gz, Release, Release.gpg and
#   InRelease signed by signing-key.sh's chosen subkey;
# - repo-deb-upload.sh validates the tree allowlist, live KEY.gpg, Release.gpg
#   and InRelease signatures, SHA-256 hash chain, downgrade guard, upload order
#   (.deb immutable first, metadata no-cache last) and rollback on a failed
#   mid-upload write.
#
# Usage: scripts/packaging/test-repo-deb.sh
# Skips (exit 0) without dpkg-deb, apt-ftparchive, dpkg or gpg.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scripts="$root/scripts/packaging"
for tool in dpkg-deb apt-ftparchive dpkg gpg gzip sha256sum; do
  command -v "$tool" >/dev/null || { echo "test-repo-deb: skipped, $tool is not installed"; exit 0; }
done

work="$(mktemp -d)"
cleanup() {
  for home in "$work"/*/; do gpgconf --homedir "$home" --kill all 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "test-repo-deb: $1" >&2; exit 1; }

make_key() {
  local name="$1" home="$work/maker-$1" fpr
  mkdir -m 700 "$home"
  GNUPGHOME="$home" gpg --batch --quiet --pinentry-mode loopback --passphrase "pw-$name" \
    --quick-generate-key "Dettivo Deb Test $name <test@example.invalid>" ed25519 cert never 2>/dev/null
  fpr="$(GNUPGHOME="$home" gpg --with-colons --list-keys 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
  GNUPGHOME="$home" gpg --batch --quiet --pinentry-mode loopback --passphrase "pw-$name" \
    --quick-add-key "$fpr" ed25519 sign 2y 2>/dev/null
  echo "$fpr"
}
subkey() {
  GNUPGHOME="$work/maker-$1" gpg --with-colons --list-keys 2>/dev/null |
    awk -F: '$1 == "sub" { s = 1; next } $1 == "fpr" && s { print $10; exit }'
}
export_secret() {
  GNUPGHOME="$work/maker-$1" gpg --batch --pinentry-mode loopback --passphrase "pw-$1" --armor --export-secret-keys 2>/dev/null
}

fpr="$(make_key good)"
make_key other >/dev/null
GPG_PRIVATE_KEY="$(export_secret good)" GPG_PASSPHRASE="pw-good" DETTIVO_SIGNING_FINGERPRINT="$fpr" \
  "$scripts/signing-key.sh" "$work/sign" >/dev/null

stub_deb() {
  local ver="$1" suite="trixie" dir="$work/stub-$1"
  mkdir -p "$dir/DEBIAN" "$dir/usr/share/doc/dettivo"
  printf 'stub %s\n' "$ver" >"$dir/usr/share/doc/dettivo/README"
  cat >"$dir/DEBIAN/control" <<EOF
Package: dettivo
Version: ${ver}-1.${suite}
Architecture: amd64
Maintainer: Test <test@example.invalid>
Description: Stub dettivo package
EOF
  dpkg-deb --root-owner-group --build "$dir" "$work/dettivo_${ver}-1.${suite}_amd64.deb" >/dev/null
  echo "$work/dettivo_${ver}-1.${suite}_amd64.deb"
}

export GNUPGHOME="$work/sign"
d1="$(stub_deb 0.0.1)"
d2="$(stub_deb 0.0.2)"
dir="$("$scripts/repo-deb.sh" "$d1" debian-13 "$work/tree-1")"
[ "$dir" = "$work/tree-1/deb/debian-13" ] || fail "unexpected repo-deb output: $dir"
"$scripts/repo-deb.sh" "$d2" debian-13 "$work/tree-2" >/dev/null

# Verify subkey signature and content-addressed byte-identical .deb in pool.
d1_sha12="$(sha256sum "$d1" | cut -c1-12)"
d1_rel="pool/main/d/dettivo/$d1_sha12/$(basename "$d1")"
cmp -s "$d1" "$dir/$d1_rel" || fail "pool .deb must equal input .deb"
for sig_cmd in "gpg --status-fd 1 --verify $dir/dists/trixie/Release.gpg $dir/dists/trixie/Release" \
               "gpg --status-fd 1 --verify $dir/dists/trixie/InRelease"; do
  # shellcheck disable=SC2086
  signer="$($sig_cmd 2>/dev/null | awk '$2 == "VALIDSIG" { print $3; exit }')"
  [ "$signer" = "$(subkey good)" ] || fail "signature not made by chosen subkey ($sig_cmd)"
done

"$scripts/repo-deb.sh" "$d1" debian-13 "$work/tree-1" >/dev/null 2>&1 &&
  fail "non-empty target dir must be refused"
unset GNUPGHOME

# Upload dry-run checks against a file:// base.
publish() {
  local dir="$work/$1" name
  shift
  mkdir -p "$dir"
  for name in "$@"; do GNUPGHOME="$work/maker-$name" gpg --armor --export >>"$dir/KEY.gpg" 2>/dev/null; done
  echo "file://$dir"
}
upload() {
  local base="$1" tree="$2"
  shift 2
  DETTIVO_PKG_BASE="$base" DETTIVO_SIGNING_FINGERPRINT="$fpr" \
    "$scripts/repo-deb-upload.sh" "$@" debian-13 "$tree"
}

good_base="$(publish base-good good)"
plan="$(upload "$good_base" "$work/tree-1" --dry-run)" || fail "dry run on valid tree failed"
first_upload="$(printf '%s\n' "$plan" | sed -n 's/^upload \([^ ]*\) .*/\1/p' | head -n 1)"
last_upload="$(printf '%s\n' "$plan" | sed -n 's/^upload \([^ ]*\) .*/\1/p' | tail -n 1)"
[ "$first_upload" = "deb/debian-13/$d1_rel" ] || fail "deb must upload first: $first_upload"
[ "$last_upload" = "deb/debian-13/dists/trixie/InRelease" ] || fail "InRelease must upload last: $last_upload"
printf '%s\n' "$plan" | grep -q "$d1_rel (public, max-age=31536000, immutable)" || fail ".deb must be immutable"
printf '%s\n' "$plan" | grep -q 'dists/trixie/InRelease (no-cache)' || fail "InRelease must be no-cache"

upload "$(publish base-other other)" "$work/tree-1" --dry-run >/dev/null 2>&1 &&
  fail "wrong KEY.gpg must fail"
upload "$(publish base-two good other)" "$work/tree-1" --dry-run >/dev/null 2>&1 &&
  fail "two-key KEY.gpg must fail"

# Extra file must be refused.
cp -a "$work/tree-1" "$work/tree-extra"
touch "$work/tree-extra/deb/debian-13/stray"
upload "$good_base" "$work/tree-extra" --dry-run >/dev/null 2>&1 &&
  fail "extra file must be refused"

# Downgrade guard against a live 0.0.2 base, plus tampered live Packages refusal.
cp -a "$work/tree-2/deb" "$work/base-good/"
upload "$good_base" "$work/tree-1" --dry-run >/dev/null 2>&1 &&
  fail "downgrade without DETTIVO_ALLOW_DOWNGRADE=1 must fail"
DETTIVO_ALLOW_DOWNGRADE=1 upload "$good_base" "$work/tree-1" --dry-run >/dev/null ||
  fail "downgrade with DETTIVO_ALLOW_DOWNGRADE=1 must pass"
cp -a "$work/base-good" "$work/base-tampered"
printf 'X-Tampered: yes\n' >>"$work/base-tampered/deb/debian-13/dists/trixie/main/binary-amd64/Packages"
upload "file://$work/base-tampered" "$work/tree-2" --dry-run >/dev/null 2>&1 &&
  fail "tampered live Packages must be refused"

# Mid-upload rollback test with a stand-in aws binary that fails on InRelease.
mkdir -p "$work/fakebin" "$work/bucket"
cp -a "$work/tree-1/deb" "$work/bucket/"
cp "$work/base-good/KEY.gpg" "$work/bucket/KEY.gpg"
cat >"$work/fakebin/aws" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[ "${AWS_REQUEST_CHECKSUM_CALCULATION:-}" = when_required ] || { echo "missing R2 checksum env" >&2; exit 9; }
[ "${AWS_RESPONSE_CHECKSUM_VALIDATION:-}" = when_required ] || { echo "missing R2 response env" >&2; exit 9; }
if [ "$1" = s3 ] && [ "$2" = cp ]; then
  src="${@: -2:1}"
  dst="${@: -1:1}"
  rel="${dst#s3://test-bucket/}"
  if [ -n "${FAIL_ONCE_KEY:-}" ] && [ "$rel" = "$FAIL_ONCE_KEY" ] && [ ! -f "$FAKE_BUCKET/.failed" ]; then
    touch "$FAKE_BUCKET/.failed"
    exit 1
  fi
  mkdir -p "$(dirname "$FAKE_BUCKET/$rel")"
  cp "$src" "$FAKE_BUCKET/$rel"
  exit 0
fi
exit 1
EOF
chmod +x "$work/fakebin/aws"

if PATH="$work/fakebin:$PATH" FAKE_BUCKET="$work/bucket" FAIL_ONCE_KEY="deb/debian-13/dists/trixie/InRelease" \
  DETTIVO_PKG_BUCKET="test-bucket" DETTIVO_PKG_BASE="file://$work/bucket" DETTIVO_SIGNING_FINGERPRINT="$fpr" \
  R2_ENDPOINT="https://example.invalid" R2_ACCESS_KEY_ID="k" R2_SECRET_ACCESS_KEY="s" \
  "$scripts/repo-deb-upload.sh" debian-13 "$work/tree-2" >/dev/null 2>&1; then
  fail "upload must fail when aws fails on InRelease"
fi
cmp -s "$work/bucket/deb/debian-13/dists/trixie/Release" "$work/tree-1/deb/debian-13/dists/trixie/Release" ||
  fail "rollback must restore previous Release"
cmp -s "$work/bucket/deb/debian-13/dists/trixie/InRelease" "$work/tree-1/deb/debian-13/dists/trixie/InRelease" ||
  fail "rollback must restore previous InRelease"

echo "test-repo-deb: ok"
