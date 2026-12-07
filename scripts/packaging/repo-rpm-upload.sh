#!/usr/bin/env bash
# Publish one signed RPM repository tree to the package bucket behind
# https://pkg.dettivo.dev/rpm/<distro>/x86_64/ (Cloudflare R2, ADR 0113).
# Mirrors scripts/packaging/repo-upload.sh: validates tree allowlist, live
# KEY.gpg, RPM header signature (rpmkeys), repomd.xml.asc signature, metadata
# checksums, downgrade guard, uploads immutable RPM + hashed repodata files
# first and repomd.xml(.asc) no-cache last with live snapshot rollback, then
# reads back and verifies repomd.xml.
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

mapfile -t packages < <(find "$root_dir" -maxdepth 1 -name 'dettivo-*-*.x86_64.rpm' ! -name '*-debug*.rpm' -printf '%f\n')
[ "${#packages[@]}" = 1 ] || fail "$root_dir must hold exactly one dettivo RPM, not ${#packages[@]}"
package="${packages[0]}"

repomd="$root_dir/repodata/repomd.xml"
[ -f "$repomd" ] && [ ! -L "$repomd" ] || fail "$prefix/repodata/repomd.xml is missing"
[ -f "$repomd.asc" ] && [ ! -L "$repomd.asc" ] || fail "$prefix/repodata/repomd.xml.asc is missing"

# Parse hashed metadata locations and sha256 digests from repomd.xml.
mapfile -t repodata_entries < <(python3 - "$repomd" <<'PY'
import sys, xml.etree.ElementTree as ET
ns = {"r": "http://linux.duke.edu/metadata/repo"}
root = ET.parse(sys.argv[1]).getroot()
for data in root.findall("r:data", ns):
    loc = data.find("r:location", ns)
    cs = data.find("r:checksum", ns)
    if loc is None or cs is None:
        sys.exit("repomd.xml entry missing location or checksum")
    href = loc.attrib.get("href", "")
    algo = cs.attrib.get("type", "")
    if not href.startswith("repodata/") or "/" in href[len("repodata/"):] or algo != "sha256":
        sys.exit(f"unexpected repomd entry: {href} ({algo})")
    print(f"{href} {cs.text.strip()}")
PY
)
[ "${#repodata_entries[@]}" -gt 0 ] || fail "repomd.xml lists no metadata files"

hashed_files=()
for entry in "${repodata_entries[@]}"; do
  href="${entry%% *}"
  want_sha="${entry#* }"
  [ -f "$root_dir/$href" ] && [ ! -L "$root_dir/$href" ] || fail "$prefix/$href is missing or not a regular file"
  got_sha="$(sha256sum "$root_dir/$href" | awk '{ print $1 }')"
  [ "$got_sha" = "$want_sha" ] || fail "$prefix/$href SHA256 mismatch against repomd.xml"
  hashed_files+=("$href")
done

wanted=("$package" "${hashed_files[@]}" "repodata/repomd.xml" "repodata/repomd.xml.asc")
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

mkdir -m 700 "$work/gnupg" "$work/rpmdb"
export GNUPGHOME="$work/gnupg"
r2_verify_published_key "$base" "$expected" "$work"

# Verify repomd.xml.asc and the in-place RPM signature against the published release key.
r2_signed_by_release "$expected" "$repomd.asc" "$repomd" ||
  fail "$prefix/repodata/repomd.xml.asc is not a good signature by the release key"
rpmkeys --dbpath "$work/rpmdb" --import "$work/KEY.gpg"
sig_out="$(rpmkeys --dbpath "$work/rpmdb" --checksig "$root_dir/$package")"
grep -q 'digests signatures OK' <<<"$sig_out" || fail "$prefix/$package signature did not verify: $sig_out"

# Snapshot live repomd.xml and repomd.xml.asc before any write.
for rel in repodata/repomd.xml repodata/repomd.xml.asc; do
  r2_fetch_live "$base" "$prefix/$rel" "$work/previous/$rel" || true
done

# Compare new EVR against live primary metadata (if present).
new="$(rpm -qp --qf '%{VERSION}-%{RELEASE}' "$root_dir/$package" 2>/dev/null)"
[ -n "$new" ] || fail "$prefix/$package has no Version-Release"
live=""
if [ -f "$work/previous/repodata/repomd.xml" ]; then
  live_primary="$(python3 - "$work/previous/repodata/repomd.xml" <<'PY'
import sys, xml.etree.ElementTree as ET
ns = {"r": "http://linux.duke.edu/metadata/repo"}
root = ET.parse(sys.argv[1]).getroot()
for data in root.findall("r:data", ns):
    if data.attrib.get("type") == "primary":
        loc = data.find("r:location", ns)
        if loc is not None:
            print(loc.attrib.get("href", ""))
            break
PY
)"
  [ -n "$live_primary" ] || fail "live $base/$prefix/repodata/repomd.xml has no primary entry"
  r2_fetch_live "$base" "$prefix/$live_primary" "$work/previous/$live_primary" ||
    fail "live $base/$prefix/$live_primary could not be read"
  live="$(python3 - "$work/previous/$live_primary" <<'PY'
import gzip, lzma, sys, xml.etree.ElementTree as ET
path = sys.argv[1]
if path.endswith(".gz"):
    data = gzip.open(path, "rb").read()
elif path.endswith(".xz"):
    data = lzma.open(path, "rb").read()
elif path.endswith(".zst"):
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
  [ -n "$live" ] || fail "live $base/$prefix/$live_primary lists no dettivo version"
fi

if [ -n "$live" ] && [ "${DETTIVO_ALLOW_DOWNGRADE:-}" != 1 ]; then
  cmp_rc="$(rpm --eval "%{lua:print(rpm.vercmp('$new', '$live'))}")"
  if [ "$cmp_rc" -lt 0 ]; then
    fail "dettivo $new is older than published $live; set DETTIVO_ALLOW_DOWNGRADE=1 to publish it anyway"
  fi
fi
echo "repo-rpm-upload: $distro dettivo ${live:-(none)} -> $new"

immutable="public, max-age=31536000, immutable"
fresh="no-cache"

# Upload immutable RPM and hashed repodata files first.
r2_put "$dry_run" "$bucket" "$root_dir/$package" "$prefix/$package" "$immutable" "application/x-rpm"
for rel in "${hashed_files[@]}"; do
  r2_put "$dry_run" "$bucket" "$root_dir/$rel" "$prefix/$rel" "$immutable"
done

if [ "$dry_run" = 0 ]; then
  # shellcheck disable=SC2329
  restore() {
    echo "repo-rpm-upload: repomd upload did not finish; restoring previous repomd.xml" >&2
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
meta_done=1
[ "$dry_run" = 1 ] && exit 0

for attempt in 1 2 3 4 5; do
  curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.xml" "$base/$prefix/repodata/repomd.xml" &&
    curl -fsSL -H 'Cache-Control: no-cache' -o "$work/check.xml.asc" "$base/$prefix/repodata/repomd.xml.asc" &&
    cmp -s "$work/check.xml" "$repomd" &&
    cmp -s "$work/check.xml.asc" "$repomd.asc" &&
    r2_signed_by_release "$expected" "$work/check.xml.asc" "$work/check.xml" && {
    echo "repo-rpm-upload: $base/$prefix/repodata/repomd.xml lists dettivo $new and verifies"
    exit 0
  }
  sleep $((attempt * 5))
done
fail "$base/$prefix/repodata/repomd.xml does not match the upload or does not verify"
