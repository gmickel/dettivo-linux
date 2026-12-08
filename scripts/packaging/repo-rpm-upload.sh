#!/usr/bin/env bash
# Publish one signed RPM repository tree to the package bucket behind
# https://pkg.dettivo.dev/rpm/<distro>/x86_64/ (Cloudflare R2, ADR 0113).
# Mirrors scripts/packaging/repo-upload.sh: validates tree allowlist, live
# KEY.gpg, RPM header signature (rpmkeys), repomd.xml.asc signature, metadata
# checksums, authenticated live snapshot for downgrade guard and rollback,
# uploads immutable content-addressed RPM + hashed repodata files first and
# repomd.xml(.asc) no-cache last, and only disables rollback after public
# read-back of repomd.xml, repomd.xml.asc and primary metadata verifies.
#
# Usage: scripts/packaging/repo-rpm-upload.sh [--dry-run] <fedora|opensuse> <tree>
set -euo pipefail

dry_run=0
if [ "${1:-}" = --dry-run ]; then dry_run=1; shift; fi
distro="${1:?usage: repo-rpm-upload.sh [--dry-run] <fedora|opensuse> <tree>}"
tree="${2:?usage: repo-rpm-upload.sh [--dry-run] <fedora|opensuse> <tree>}"

case "$distro" in
  fedora|opensuse) ;;
  *) echo "repo-rpm-upload: distro must be fedora or opensuse" >&2; exit 1 ;;
esac

bucket="${DETTIVO_PKG_BUCKET:-dettivo-packages}"
base="${DETTIVO_PKG_BASE:-https://pkg.dettivo.dev}"
expected="${DETTIVO_SIGNING_FINGERPRINT:-1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB}"
fail() { echo "repo-rpm-upload: $1" >&2; exit 1; }

scripts_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/packaging/repo-r2.sh
source "$scripts_dir/repo-r2.sh"

r2_require_creds "$dry_run"
for tool in curl gpg rpm rpmkeys python3 sha256sum; do
  command -v "$tool" >/dev/null || fail "$tool is not installed"
done

prefix="rpm/$distro/x86_64"
root_dir="$tree/$prefix"
[ -d "$root_dir/repodata" ] || fail "$root_dir/repodata is missing; run scripts/packaging/repo-rpm.sh"

mapfile -t packages < <(cd "$root_dir" && find packages -mindepth 2 -maxdepth 2 -name 'dettivo-*-*.x86_64.rpm' ! -name '*-debug*.rpm' -printf '%p\n' 2>/dev/null)
[ "${#packages[@]}" = 1 ] || fail "$root_dir/packages must hold exactly one dettivo RPM, not ${#packages[@]}"
package_rel="${packages[0]}"
case "$package_rel" in
  packages/[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]/dettivo-*-*.x86_64.rpm) ;;
  *) fail "unexpected RPM path: $package_rel" ;;
esac
rpm_sha12="$(sha256sum "$root_dir/$package_rel" | cut -c1-12)"
[ "${package_rel#packages/}" = "$rpm_sha12/$(basename "$package_rel")" ] ||
  fail "$package_rel directory prefix does not match its SHA-256 ($rpm_sha12)"

repomd="$root_dir/repodata/repomd.xml"
[ -f "$repomd" ] && [ ! -L "$repomd" ] || fail "$prefix/repodata/repomd.xml is missing"
[ -f "$repomd.asc" ] && [ ! -L "$repomd.asc" ] || fail "$prefix/repodata/repomd.xml.asc is missing"

# Parse hashed metadata locations, types and sha256 digests from repomd.xml.
mapfile -t repodata_entries < <(python3 - "$repomd" <<'PY'
import re, sys, xml.etree.ElementTree as ET
ns = {"r": "http://linux.duke.edu/metadata/repo"}
root = ET.parse(sys.argv[1]).getroot()
pat = re.compile(r"^repodata/[A-Za-z0-9._-]+$")
for data in root.findall("r:data", ns):
    dtype = data.attrib.get("type", "")
    loc = data.find("r:location", ns)
    cs = data.find("r:checksum", ns)
    if loc is None or cs is None:
        sys.exit("repomd.xml entry missing location or checksum")
    href = loc.attrib.get("href", "")
    algo = cs.attrib.get("type", "")
    if not pat.match(href) or algo != "sha256":
        sys.exit(f"unexpected repomd entry: {href} ({algo})")
    print(f"{dtype} {href} {cs.text.strip()}")
PY
)
[ "${#repodata_entries[@]}" -gt 0 ] || fail "repomd.xml lists no metadata files"

hashed_files=()
new_primary_href=""
new_primary_sha=""
for entry in "${repodata_entries[@]}"; do
  read -r dtype href want_sha <<<"$entry"
  [ -f "$root_dir/$href" ] && [ ! -L "$root_dir/$href" ] || fail "$prefix/$href is missing or not a regular file"
  got_sha="$(sha256sum "$root_dir/$href" | awk '{ print $1 }')"
  [ "$got_sha" = "$want_sha" ] || fail "$prefix/$href SHA256 mismatch against repomd.xml"
  hashed_files+=("$href")
  if [ "$dtype" = primary ]; then
    new_primary_href="$href"
    new_primary_sha="$want_sha"
  fi
done
[ -n "$new_primary_href" ] || fail "repomd.xml has no primary entry"

wanted=("$package_rel" "${hashed_files[@]}" "repodata/repomd.xml" "repodata/repomd.xml.asc")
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

mkdir -m 700 "$work/gnupg" "$work/rpmdb"
export GNUPGHOME="$work/gnupg"
r2_verify_published_key "$base" "$expected" "$work"

# Verify repomd.xml.asc and the in-place RPM signature against the published release key.
r2_signed_by_release "$expected" "$repomd.asc" "$repomd" ||
  fail "$prefix/repodata/repomd.xml.asc is not a good signature by the release key"
rpmkeys --dbpath "$work/rpmdb" --import "$work/KEY.gpg"
sig_out="$(rpmkeys --dbpath "$work/rpmdb" --checksig "$root_dir/$package_rel")"
grep -q 'digests signatures OK' <<<"$sig_out" || fail "$prefix/$package_rel signature did not verify: $sig_out"

# Snapshot and authenticate live repomd.xml + repomd.xml.asc before any write.
have_live_xml=0
have_live_asc=0
r2_fetch_live "$base" "$prefix/repodata/repomd.xml" "$work/previous/repodata/repomd.xml" && have_live_xml=1 || true
r2_fetch_live "$base" "$prefix/repodata/repomd.xml.asc" "$work/previous/repodata/repomd.xml.asc" && have_live_asc=1 || true
if [ "$have_live_xml" != "$have_live_asc" ]; then
  fail "live $base/$prefix/repodata/repomd.xml and .asc are out of sync; refusing to continue"
fi

# Compare new EVR against authenticated live primary metadata (if present).
new="$(rpm -qp --qf '%{VERSION}-%{RELEASE}' "$root_dir/$package_rel" 2>/dev/null)"
[ -n "$new" ] || fail "$prefix/$package_rel has no Version-Release"
live=""
if [ "$have_live_xml" = 1 ]; then
  r2_signed_by_release "$expected" "$work/previous/repodata/repomd.xml.asc" "$work/previous/repodata/repomd.xml" ||
    fail "live $base/$prefix/repodata/repomd.xml.asc failed signature verification"
  read -r live_primary_href live_primary_sha < <(python3 - "$work/previous/repodata/repomd.xml" <<'PY'
import re, sys, xml.etree.ElementTree as ET
ns = {"r": "http://linux.duke.edu/metadata/repo"}
root = ET.parse(sys.argv[1]).getroot()
pat = re.compile(r"^repodata/[A-Za-z0-9._-]+$")
for data in root.findall("r:data", ns):
    if data.attrib.get("type") == "primary":
        loc = data.find("r:location", ns)
        cs = data.find("r:checksum", ns)
        if loc is None or cs is None:
            sys.exit("live repomd.xml primary entry missing location or checksum")
        href = loc.attrib.get("href", "")
        algo = cs.attrib.get("type", "")
        if not pat.match(href) or algo != "sha256":
            sys.exit(f"unsafe live primary entry: {href} ({algo})")
        print(f"{href} {cs.text.strip()}")
        sys.exit(0)
sys.exit("live repomd.xml has no primary entry")
PY
  )
  # Download to a fixed scratch path, never using the remote href as a local path.
  r2_fetch_live "$base" "$prefix/$live_primary_href" "$work/previous/live-primary" ||
    fail "live $base/$prefix/$live_primary_href could not be read"
  got_live_sha="$(sha256sum "$work/previous/live-primary" | awk '{ print $1 }')"
  [ "$got_live_sha" = "$live_primary_sha" ] ||
    fail "live $base/$prefix/$live_primary_href SHA256 does not match signed repomd.xml"
  live="$(python3 - "$work/previous/live-primary" "$live_primary_href" <<'PY'
import gzip, lzma, sys, xml.etree.ElementTree as ET
path, href = sys.argv[1], sys.argv[2]
if href.endswith(".gz"):
    data = gzip.open(path, "rb").read()
elif href.endswith(".xz"):
    data = lzma.open(path, "rb").read()
elif href.endswith(".zst"):
    import subprocess
    data = subprocess.check_output(["zstd", "-dc", path])
else:
    data = open(path, "rb").read()
root = ET.fromstring(data)
ns = {"c": "http://linux.duke.edu/metadata/common"}
for pkg in root.findall("c:package", ns):
    name = pkg.find("c:name", ns)
    ver = pkg.find("c:version", ns)
    if name is not None and name.text == "dettivo" and ver is not None:
        print(f"{ver.attrib['ver']}-{ver.attrib['rel']}")
        break
PY
)"
  [ -n "$live" ] || fail "live $base/$prefix/$live_primary_href lists no dettivo version"
fi

# Compare RPM version-release pairs strictly as data in Python (never eval).
if [ -n "$live" ] && [ "${DETTIVO_ALLOW_DOWNGRADE:-}" != 1 ]; then
  cmp_rc="$(python3 - "$new" "$live" <<'PY'
import re, sys

def cmp_seg(a: str, b: str) -> int:
    def tokenize(s: str):
        return re.findall(r"[0-9]+|[A-Za-z]+|~|\^", s)
    ta, tb = tokenize(a), tokenize(b)
    i = 0
    while i < len(ta) or i < len(tb):
        sa = ta[i] if i < len(ta) else ""
        sb = tb[i] if i < len(tb) else ""
        if sa == sb:
            i += 1
            continue
        if sa == "~": return -1
        if sb == "~": return 1
        if sa == "": return -1 if sb != "^" else -1
        if sb == "": return 1 if sa != "^" else 1
        if sa == "^": return -1
        if sb == "^": return 1
        if sa.isdigit() and sb.isdigit():
            ia, ib = int(sa), int(sb)
            if ia != ib:
                return -1 if ia < ib else 1
        elif sa.isdigit():
            return 1
        elif sb.isdigit():
            return -1
        else:
            return -1 if sa < sb else 1
        i += 1
    return 0

def split_vr(vr: str):
    parts = vr.split("-", 1)
    return parts[0], (parts[1] if len(parts) > 1 else "")

v1, r1 = split_vr(sys.argv[1])
v2, r2 = split_vr(sys.argv[2])
c = cmp_seg(v1, v2)
if c == 0:
    c = cmp_seg(r1, r2)
print(c)
PY
)"
  if [ "$cmp_rc" -lt 0 ]; then
    fail "dettivo $new is older than published $live; set DETTIVO_ALLOW_DOWNGRADE=1 to publish it anyway"
  fi
fi
echo "repo-rpm-upload: $distro dettivo ${live:-(none)} -> $new"

immutable="public, max-age=31536000, immutable"
fresh="no-cache"

# Upload immutable content-addressed RPM and hashed repodata files first.
r2_put "$dry_run" "$bucket" "$root_dir/$package_rel" "$prefix/$package_rel" "$immutable" "application/x-rpm"
for rel in "${hashed_files[@]}"; do
  r2_put "$dry_run" "$bucket" "$root_dir/$rel" "$prefix/$rel" "$immutable"
done

if [ "$dry_run" = 0 ]; then
  # shellcheck disable=SC2329
  restore() {
    echo "repo-rpm-upload: repomd publish or verification failed; restoring previous repomd.xml" >&2
    local failed=0 rel
    for rel in repodata/repomd.xml.asc repodata/repomd.xml; do
      if [ -f "$work/previous/$rel" ]; then
        r2_put 0 "$bucket" "$work/previous/$rel" "$prefix/$rel" "$fresh" || failed=1
      else
        r2_rm "$bucket" "$prefix/$rel" || failed=1
      fi
    done
    if [ "$failed" = 1 ]; then
      echo "repo-rpm-upload: restoring previous repomd.xml failed too; publish a release again now" >&2
    fi
  }
fi

meta_started=1
r2_put "$dry_run" "$bucket" "$repomd.asc" "$prefix/repodata/repomd.xml.asc" "$fresh" "text/plain; charset=utf-8"
r2_put "$dry_run" "$bucket" "$repomd" "$prefix/repodata/repomd.xml" "$fresh" "application/xml"
if [ "$dry_run" = 1 ]; then
  meta_done=1
  exit 0
fi

# Verify public read-back (repomd.xml, repomd.xml.asc, primary metadata and
# content-addressed RPM checksum) before disabling rollback.
for attempt in 1 2 3 4 5; do
  bust="rb-$(date +%s)-$$-$attempt"
  if curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.xml" "$(r2_public_url "$base" "$prefix/repodata/repomd.xml" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.xml.asc" "$(r2_public_url "$base" "$prefix/repodata/repomd.xml.asc" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.primary" "$(r2_public_url "$base" "$prefix/$new_primary_href" "$bust")" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.rpm" "$(r2_public_url "$base" "$prefix/$package_rel" "$bust")" &&
    r2_same_file "$work/check.xml" "$repomd" &&
    r2_same_file "$work/check.xml.asc" "$repomd.asc" &&
    [ "$(sha256sum "$work/check.primary" | awk '{ print $1 }')" = "$new_primary_sha" ] &&
    r2_same_file "$work/check.rpm" "$root_dir/$package_rel" &&
    r2_signed_by_release "$expected" "$work/check.xml.asc" "$work/check.xml"; then
    meta_done=1
    echo "repo-rpm-upload: $base/$prefix/repodata/repomd.xml lists dettivo $new and verifies"
    exit 0
  fi
  sleep $((attempt * 5))
done
fail "$base/$prefix/repodata/repomd.xml did not verify on public read-back"
