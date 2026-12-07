#!/usr/bin/env bash
# The signed RPM repository proves itself with throwaway keys, stub .rpm
# packages and a stand-in bucket, never the release key or R2 (ADR 0113):
# - repo-rpm.sh signs the RPM in place with rpmsign using signing-key.sh's
#   subkey (changing the RPM checksum vs the unsigned input), creates repodata
#   with createrepo_c and detach-signs repodata/repomd.xml.asc;
# - repo-rpm-upload.sh validates the tree allowlist, live KEY.gpg, RPM header
#   signature (rpmkeys), repomd.xml.asc signature, repodata SHA-256 checksums,
#   downgrade guard, upload order (RPM + hashed repodata immutable first,
#   repomd.xml(.asc) no-cache last) and rollback on a failed mid-upload write.
#
# Usage: scripts/packaging/test-repo-rpm.sh
# Skips (exit 0) without rpmbuild, rpmsign, rpmkeys, createrepo_c, gpg or python3.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scripts="$root/scripts/packaging"
for tool in rpmbuild rpmsign rpmkeys createrepo_c gpg python3 sha256sum; do
  command -v "$tool" >/dev/null || { echo "test-repo-rpm: skipped, $tool is not installed"; exit 0; }
done

work="$(mktemp -d)"
cleanup() {
  for home in "$work"/*/; do gpgconf --homedir "$home" --kill all 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "test-repo-rpm: $1" >&2; exit 1; }

make_key() {
  local name="$1" home="$work/maker-$1" fpr
  mkdir -m 700 "$home"
  GNUPGHOME="$home" gpg --batch --quiet --pinentry-mode loopback --passphrase "pw-$name" \
    --quick-generate-key "Dettivo Rpm Test $name <test@example.invalid>" ed25519 cert never 2>/dev/null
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

stub_rpm() {
  local ver="$1" top="$work/rpmbuild-$1" spec="$work/stub-$1.spec"
  mkdir -p "$top"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
  cat >"$spec" <<EOF
%global debug_package %{nil}
Name:           dettivo
Version:        $ver
Release:        1.fedora
Summary:        Stub dettivo RPM
License:        GPL-3.0-or-later
BuildArch:      x86_64
%description
Stub RPM for testing.
%install
mkdir -p %{buildroot}/usr/share/doc/dettivo
echo "stub $ver" > %{buildroot}/usr/share/doc/dettivo/README
%files
/usr/share/doc/dettivo/README
EOF
  rpmbuild --quiet --define "_topdir $top" -bb "$spec"
  echo "$top/RPMS/x86_64/dettivo-${ver}-1.fedora.x86_64.rpm"
}

export GNUPGHOME="$work/sign"
r1="$(stub_rpm 0.0.1)"
r2="$(stub_rpm 0.0.2)"
dir="$("$scripts/repo-rpm.sh" "$r1" fedora "$work/tree-1")"
[ "$dir" = "$work/tree-1/rpm/fedora/x86_64" ] || fail "unexpected repo-rpm output: $dir"
"$scripts/repo-rpm.sh" "$r2" fedora "$work/tree-2" >/dev/null

# Verify rpmsign modified the RPM in place (different sha256 from unsigned stub)
# and placed it under a content-addressed packages/<sha12>/ directory.
signed_rpm="$(find "$dir/packages" -mindepth 2 -maxdepth 2 -name "$(basename "$r1")" -printf '%p\n')"
[ -f "$signed_rpm" ] || fail "signed RPM not found under packages/<sha12>/"
! cmp -s "$r1" "$signed_rpm" || fail "rpmsign must embed a signature changing the RPM bytes"
rpm_rel="${signed_rpm#"$dir"/}"
signer="$(gpg --status-fd 1 --verify "$dir/repodata/repomd.xml.asc" "$dir/repodata/repomd.xml" 2>/dev/null | awk '$2 == "VALIDSIG" { print $3; exit }')"
[ "$signer" = "$(subkey good)" ] || fail "repomd.xml.asc not signed by chosen subkey"

"$scripts/repo-rpm.sh" "$r1" fedora "$work/tree-1" >/dev/null 2>&1 &&
  fail "non-empty target dir must be refused"
unset GNUPGHOME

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
    "$scripts/repo-rpm-upload.sh" "$@" fedora "$tree"
}

good_base="$(publish base-good good)"
plan="$(upload "$good_base" "$work/tree-1" --dry-run)" || fail "dry run on valid RPM tree failed"
first_upload="$(printf '%s\n' "$plan" | sed -n 's/^upload \([^ ]*\) .*/\1/p' | head -n 1)"
last_upload="$(printf '%s\n' "$plan" | sed -n 's/^upload \([^ ]*\) .*/\1/p' | tail -n 1)"
[ "$first_upload" = "rpm/fedora/x86_64/$rpm_rel" ] || fail "RPM must upload first: $first_upload"
[ "$last_upload" = "rpm/fedora/x86_64/repodata/repomd.xml" ] || fail "repomd.xml must upload last: $last_upload"
printf '%s\n' "$plan" | grep -q "$rpm_rel (public, max-age=31536000, immutable)" || fail "RPM must be immutable"
printf '%s\n' "$plan" | grep -q 'repodata/repomd.xml (no-cache)' || fail "repomd.xml must be no-cache"

upload "$(publish base-other other)" "$work/tree-1" --dry-run >/dev/null 2>&1 &&
  fail "wrong KEY.gpg must fail"
upload "$(publish base-two good other)" "$work/tree-1" --dry-run >/dev/null 2>&1 &&
  fail "two-key KEY.gpg must fail"

# Extra file must be refused.
cp -a "$work/tree-1" "$work/tree-extra"
touch "$work/tree-extra/rpm/fedora/x86_64/stray"
upload "$good_base" "$work/tree-extra" --dry-run >/dev/null 2>&1 &&
  fail "extra file must be refused"

# Downgrade guard against a live 0.0.2 base, plus tampered live repomd refusal.
cp -a "$work/tree-2/rpm" "$work/base-good/"
upload "$good_base" "$work/tree-1" --dry-run >/dev/null 2>&1 &&
  fail "downgrade without DETTIVO_ALLOW_DOWNGRADE=1 must fail"
DETTIVO_ALLOW_DOWNGRADE=1 upload "$good_base" "$work/tree-1" --dry-run >/dev/null ||
  fail "downgrade with DETTIVO_ALLOW_DOWNGRADE=1 must pass"
cp -a "$work/base-good" "$work/base-tampered"
printf '<!-- tampered -->\n' >>"$work/base-tampered/rpm/fedora/x86_64/repodata/repomd.xml"
upload "file://$work/base-tampered" "$work/tree-2" --dry-run >/dev/null 2>&1 &&
  fail "tampered live repomd.xml must be refused"

# Mid-upload rollback test with a stand-in aws binary that fails on repomd.xml.
mkdir -p "$work/fakebin" "$work/bucket"
cp -a "$work/tree-1/rpm" "$work/bucket/"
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

if PATH="$work/fakebin:$PATH" FAKE_BUCKET="$work/bucket" FAIL_ONCE_KEY="rpm/fedora/x86_64/repodata/repomd.xml" \
  DETTIVO_PKG_BUCKET="test-bucket" DETTIVO_PKG_BASE="file://$work/bucket" DETTIVO_SIGNING_FINGERPRINT="$fpr" \
  R2_ENDPOINT="https://example.invalid" R2_ACCESS_KEY_ID="k" R2_SECRET_ACCESS_KEY="s" \
  "$scripts/repo-rpm-upload.sh" fedora "$work/tree-2" >/dev/null 2>&1; then
  fail "upload must fail when aws fails on repomd.xml"
fi
cmp -s "$work/bucket/rpm/fedora/x86_64/repodata/repomd.xml" "$work/tree-1/rpm/fedora/x86_64/repodata/repomd.xml" ||
  fail "rollback must restore previous repomd.xml"
cmp -s "$work/bucket/rpm/fedora/x86_64/repodata/repomd.xml.asc" "$work/tree-1/rpm/fedora/x86_64/repodata/repomd.xml.asc" ||
  fail "rollback must restore previous repomd.xml.asc"

echo "test-repo-rpm: ok"
