#!/usr/bin/env bash
# Assemble the dettivo .rpm package from a staged release tree (or tarball)
# built by scripts/package.sh inside a Fedora or openSUSE Tumbleweed container
# (ADR 0113).
#
# Usage: scripts/packaging/package-rpm.sh --distro <fedora|opensuse> <stage-or-tarball> [out-dir]
# Writes <out-dir>/dettivo-<version>-<release>.x86_64.rpm and its .sha256,
# checks the package's file list against packaging/manifest.txt, and prints
# the .rpm path on the last line.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fail() { echo "package-rpm: $1" >&2; exit 1; }

distro=""
while [ $# -gt 0 ]; do
  case "$1" in
    --distro) distro="${2:?--distro requires fedora or opensuse}"; shift 2 ;;
    -*) fail "unknown option $1" ;;
    *) break ;;
  esac
done
case "$distro" in
  fedora|opensuse) ;;
  *) fail "--distro must be fedora or opensuse (got '${distro:-none}')" ;;
esac

source_path="${1:?usage: package-rpm.sh --distro <fedora|opensuse> <stage-or-tarball> [out-dir]}"
out="${2:-$root/build/rpm}"
for tool in rpmbuild rpm; do
  command -v "$tool" >/dev/null || fail "$tool is not installed"
done

version="$(grep -m1 -E '^version = ' "$root/Cargo.toml" | sed -E 's/version = "([^"]+)"/\1/')"
spec="$root/packaging/rpm/dettivo.spec"
spec_version="$(awk '$1 == "Version:" { print $2; exit }' "$spec")"
[ "$spec_version" = "$version" ] || fail "$spec says Version: $spec_version, Cargo.toml says $version"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

stage=""
if [ -d "$source_path" ]; then
  stage="$(cd "$source_path" && pwd)"
elif [ -f "$source_path" ]; then
  tar --zstd -xf "$source_path" -C "$work"
  stage="$work/dettivo-${version}-linux-x86_64"
else
  fail "$source_path does not exist"
fi
[ -d "$stage/usr" ] || fail "$stage/usr is missing"

"$root/scripts/packaging/check-manifest.sh" "$stage"

topdir="$work/rpmbuild"
mkdir -p "$topdir"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}

release_tag="1.fedora"
if [ "$distro" = opensuse ]; then
  release_tag="1.opensuse"
fi

rpmbuild --quiet \
  --define "_topdir $topdir" \
  --define "_dettivo_stage $stage" \
  --define "_dettivo_release $release_tag" \
  -bb "$spec"

mapfile -t built < <(find "$topdir/RPMS/x86_64" -maxdepth 1 -name "dettivo-${version}-*.x86_64.rpm" ! -name '*-debug*.rpm' -printf '%p\n')
[ "${#built[@]}" = 1 ] || fail "expected 1 built RPM, found ${#built[@]}"
rpm_file="${built[0]}"
rpm_name="$(basename "$rpm_file")"

# Verify the packaged regular/symlink file list matches packaging/manifest.txt.
rpm -qp --qf '[%{FILEMODES:perms} %{FILENAMES}\n]' "$rpm_file" \
  | awk '$1 !~ /^d/ { print "dettivo " $2 }' >"$work/files.list"
"$root/scripts/packaging/check-manifest.sh" --files "$work/files.list"

mkdir -p "$out"
out="$(cd "$out" && pwd)"
cp "$rpm_file" "$out/$rpm_name"
(cd "$out" && sha256sum "$rpm_name" >"$rpm_name.sha256")
echo "$out/$rpm_name"
