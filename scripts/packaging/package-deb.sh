#!/usr/bin/env bash
# Assemble the dettivo .deb package from a staged release tree (or tarball)
# built by scripts/package.sh inside a Debian 13 (trixie) or Ubuntu 26.04 LTS
# (resolute) container (ADR 0113).
#
# Usage: scripts/packaging/package-deb.sh --suite <trixie|resolute> <stage-or-tarball> [out-dir]
# Writes <out-dir>/dettivo_<version>-1~<suite>_amd64.deb and its .sha256,
# checks the package's file list against packaging/manifest.txt, and prints
# the .deb path on the last line.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fail() { echo "package-deb: $1" >&2; exit 1; }

suite=""
while [ $# -gt 0 ]; do
  case "$1" in
    --suite) suite="${2:?--suite requires trixie or resolute}"; shift 2 ;;
    -*) fail "unknown option $1" ;;
    *) break ;;
  esac
done
case "$suite" in
  trixie|resolute) ;;
  *) fail "--suite must be trixie or resolute (got '${suite:-none}')" ;;
esac

source_path="${1:?usage: package-deb.sh --suite <trixie|resolute> <stage-or-tarball> [out-dir]}"
out="${2:-$root/build/deb}"
command -v dpkg-deb >/dev/null || fail "dpkg-deb is not installed"

version="$(grep -m1 -E '^version = ' "$root/Cargo.toml" | sed -E 's/version = "([^"]+)"/\1/')"
pkg_version="${version}-1~${suite}"
pkg_name="dettivo_${pkg_version}_amd64.deb"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

stage=""
if [ -d "$source_path" ]; then
  stage="$source_path"
elif [ -f "$source_path" ]; then
  tar --zstd -xf "$source_path" -C "$work"
  stage="$work/dettivo-${version}-linux-x86_64"
else
  fail "$source_path does not exist"
fi
[ -d "$stage/usr" ] || fail "$stage/usr is missing"

"$root/scripts/packaging/check-manifest.sh" "$stage"

pkg_root="$work/pkg"
mkdir -p "$pkg_root/DEBIAN"
cp -a "$stage/usr" "$pkg_root/"
# Ensure Debian package permissions are normalized (root-owned at build time).
find "$pkg_root/usr" -type d -exec chmod 755 {} +

installed_size="$(du -sk "$pkg_root/usr" | awk '{ print $1 }')"

# Explicit runtime dependencies verified on Debian 13 (trixie) and Ubuntu 26.04
# (resolute). The Qt >= 6.8.0 floor prevents installation on older releases
# such as Debian 12 or Ubuntu 24.04.
depends="$(cat <<'EOF' | tr '\n' ' ' | sed 's/, *$//'
libc6,
libstdc++6,
libqt6core6t64 (>= 6.8.0),
libqt6gui6 (>= 6.8.0),
libqt6network6 (>= 6.8.0),
libqt6dbus6 (>= 6.8.0),
libqt6widgets6 (>= 6.8.0),
libqt6concurrent6 (>= 6.8.0),
libqt6sql6 (>= 6.8.0),
libqt6xml6 (>= 6.8.0),
libqt6opengl6 (>= 6.8.0),
libqt6qml6 (>= 6.8.0),
libqt6quick6 (>= 6.8.0),
libqt6quickcontrols2-6 (>= 6.8.0),
libqt6svg6 (>= 6.8.0),
libqt6multimedia6 (>= 6.8.0),
libqt6waylandclient6 (>= 6.8.0),
qt6-wayland (>= 6.8.0),
qt6-qpa-plugins (>= 6.8.0),
qml6-module-qtquick (>= 6.8.0),
qml6-module-qtquick-controls (>= 6.8.0),
qml6-module-qtquick-layouts (>= 6.8.0),
qml6-module-qtquick-templates (>= 6.8.0),
qml6-module-qtquick-window (>= 6.8.0),
qml6-module-qtquick-shapes (>= 6.8.0),
liblayershellqtinterface6,
libtomlplusplus3t64,
libpipewire-0.3-0t64,
pipewire,
libvulkan1,
libgl1,
libegl1,
libwayland-client0,
libxkbcommon0,
hicolor-icon-theme
EOF
)"

sed \
  -e "s|@VERSION@|$version|g" \
  -e "s|@SUITE@|$suite|g" \
  -e "s|@INSTALLED_SIZE@|$installed_size|g" \
  -e "s|@DEPENDS@|$depends|g" \
  "$root/packaging/deb/control.in" >"$pkg_root/DEBIAN/control"

install -m 755 "$root/packaging/deb/postinst" "$pkg_root/DEBIAN/postinst"
(cd "$pkg_root" && find usr -type f | LC_ALL=C sort | xargs md5sum) >"$pkg_root/DEBIAN/md5sums"
chmod 644 "$pkg_root/DEBIAN/control" "$pkg_root/DEBIAN/md5sums"

mkdir -p "$out"
out="$(cd "$out" && pwd)"
dpkg-deb --root-owner-group --build "$pkg_root" "$out/$pkg_name" >/dev/null

# Verify the packaged file list matches packaging/manifest.txt.
dpkg-deb -c "$out/$pkg_name" | awk '$1 !~ /^d/ { path = $6; sub(/^\.\//, "/", path); print "dettivo " path }' >"$work/files.list"
"$root/scripts/packaging/check-manifest.sh" --files "$work/files.list"

(cd "$out" && sha256sum "$pkg_name" >"$pkg_name.sha256")
echo "$out/$pkg_name"
