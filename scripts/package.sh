#!/usr/bin/env bash
# Assemble the release tree and tarball the AUR packages repackage (ADR 0034).
#
# Usage: scripts/package.sh [--cuda | --engine <name>] [dist-dir]
# --cuda builds only the optional diarization drop-in (both diarization
# engines on CUDA), in a separate tree.
# --engine <name> builds one ggml engine (whisper, parakeet, llm or
# nemotron) on Vulkan into <dist-dir>/engines/, with the libraries it loads
# beside it, so CI builds the four side by side (ADR 0079). The full build
# builds the four the same way, one after another and never in one cargo
# build; DETTIVO_PREBUILT_ENGINES=<dir> makes it take them from <dir>.
#
# Produces <dist-dir>/dettivo-<version>-linux-x86_64/ laid out as it lands on
# the root filesystem (usr/bin, usr/lib/dettivo/engines, usr/lib/dettivo/qml,
# the systemd user units, the desktop entry, the icons, the shell completions,
# the licence and NOTICE.md), then the .tar.zst beside it with its SHA256SUMS.
# The tree carries no models and no telemetry. Every path is checked against
# packaging/manifest.txt before the tarball is written; a missing or extra
# path fails naming it.
#
# The four ggml engines are built with the Vulkan backend and fall back to
# the CPU at run time; the sherpa-onnx diarization engine runs on the CPU and
# ships the sherpa-onnx and ONNX Runtime libraries beside itself, and the
# Nemotron engine ships NeMo-Speech.cpp's two libraries beside itself;
# DETTIVO_PACKAGE_CPU_ONLY=1 is the explicit opt-out for
# a machine without the Vulkan headers (never the default, never used for a
# release). DETTIVO_GIT_SHA names the commit `dettivo --version` prints when
# the tree is built from a tarball without .git.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

cuda=0
engine=""
if [ "${1:-}" = --cuda ]; then cuda=1; shift; fi
if [ "${1:-}" = --engine ]; then engine="${2:?--engine needs a name}"; shift 2; fi
if [ "$cuda" = 1 ] && [ -n "$engine" ] || [ "${1:-}" = --cuda ] || [ "${1:-}" = --engine ]; then
  echo 'package: --cuda and --engine are separate builds; pass one' >&2
  exit 2
fi
[ "$#" -le 1 ] || { echo 'usage: package.sh [--cuda | --engine <name>] [dist-dir]' >&2; exit 2; }
ggml_engines=(whisper parakeet llm nemotron)
dist="${1:-dist}"
version="$(grep -m1 -E '^version = ' Cargo.toml | sed -E 's/version = "([^"]+)"/\1/')"
name="dettivo-${version}-linux-x86_64"
[ "$cuda" = 0 ] || name="dettivo-engines-cuda-${version}-linux-x86_64"
mkdir -p "$dist"
dist="$(cd "$dist" && pwd)"
stage="$dist/$name"
build_messages="$(mktemp)"
trap 'rm -f "$build_messages"' EXIT

# stage_libraries <sys-crate> <destination> <library>...: the libraries the
# crate's build script left under its OUT_DIR/lib in this build.
stage_libraries() {
  local crate="$1" destination="$2"
  shift 2
  local lib_dir
  lib_dir="$(jq -er -s --arg crate "$crate" '[.[] | select(.reason == "build-script-executed" and (.package_id | test("[/#]" + $crate + "[@#]"))) | .out_dir] | unique | if length == 1 then .[0] + "/lib" else error("expected one \($crate) OUT_DIR") end' "$build_messages")"
  for library in "$@"; do
    install -m 755 "$lib_dir/$library" "$destination/$library"
  done
}
nemo_libraries=(libnemo_speech_asr_c.so.1 libnemo_speech_asr.so)

archive() {
  local sums="$1"
  tar --zstd -C "$dist" --owner=0 --group=0 --numeric-owner --sort=name -cf "$dist/$name.tar.zst" "$name"
  (cd "$dist" && sha256sum "$name.tar.zst" >"$sums")
  echo "package: $dist/$name.tar.zst"
}

if [ -z "${DETTIVO_GIT_SHA:-}" ] && git -C "$root" rev-parse --short=12 HEAD >/dev/null 2>&1; then
  DETTIVO_GIT_SHA="$(git -C "$root" rev-parse --short=12 HEAD)"
  export DETTIVO_GIT_SHA
fi

if [ "$cuda" = 1 ]; then
  DETTIVO_PACKAGE=1 cargo build -p dettivo-engine-diarize -p dettivo-engine-nemotron --release \
    --features dettivo-engine-diarize/cuda,dettivo-engine-nemotron/cuda --message-format=json-render-diagnostics >"$build_messages"
  rm -rf "$stage"
  engines="$stage/usr/lib/dettivo/engines-cuda"
  mkdir -p "$engines"
  install -m 755 "${CARGO_TARGET_DIR:-target}/release/dettivo-engine-diarize" "$engines/"
  install -m 755 "${CARGO_TARGET_DIR:-target}/release/dettivo-engine-nemotron" "$engines/"
  stage_libraries sherpa-onnx-sys "$engines" libsherpa-onnx-c-api.so libonnxruntime.so \
    libonnxruntime_providers_cuda.so libonnxruntime_providers_shared.so
  stage_libraries nemo-speech-cpp-sys "$engines" "${nemo_libraries[@]}"
  install -Dm644 LICENSE "$stage/usr/share/licenses/dettivo-engines-cuda/LICENSE"
  install -Dm644 NOTICE.md "$stage/usr/share/doc/dettivo-engines-cuda/NOTICE.md"
  scripts/packaging/check-manifest.sh --cuda "$stage"
  archive SHA256SUMS-cuda
  exit 0
fi

# build_engine <name> <dir>: one ggml engine on Vulkan in a cargo build of
# its own, with the libraries it loads, flat in <dir>. Four copies of ggml
# compiling their shaders in one build lost shaders (ADR 0079).
build_engine() {
  local ggml="$1" out="$2" features=(--features "dettivo-engine-$1/vulkan")
  [ "${DETTIVO_PACKAGE_CPU_ONLY:-0}" != 1 ] || features=()
  DETTIVO_PACKAGE=1 cargo build -p "dettivo-engine-$ggml" --release --bins \
    "${features[@]}" --message-format=json-render-diagnostics >"$build_messages"
  mkdir -p "$out"
  install -m 755 "${CARGO_TARGET_DIR:-target}/release/dettivo-engine-$ggml" "$out/"
  [ "$ggml" != nemotron ] || stage_libraries nemo-speech-cpp-sys "$out" "${nemo_libraries[@]}"
  "$out/dettivo-engine-$ggml" --help >/dev/null
}

if [ -n "$engine" ]; then
  case " ${ggml_engines[*]} " in *" $engine "*) ;; *) echo "package: --engine takes one of: ${ggml_engines[*]}" >&2; exit 2 ;; esac
  build_engine "$engine" "$dist/engines"
  echo "package: $dist/engines/dettivo-engine-$engine"
  exit 0
fi

if [ "${DETTIVO_PACKAGE_CPU_ONLY:-0}" = "1" ]; then
  echo "package: DETTIVO_PACKAGE_CPU_ONLY=1, the engines are built without the Vulkan backend (not a release build)" >&2
fi

prebuilt="${DETTIVO_PREBUILT_ENGINES:-}"
if [ -z "$prebuilt" ]; then
  prebuilt="$dist/engines"
  for ggml in "${ggml_engines[@]}"; do build_engine "$ggml" "$prebuilt"; done
fi

rm -rf "$stage"
mkdir -p "$stage/usr/bin" "$stage/usr/lib/dettivo/engines"

excludes=()
for ggml in "${ggml_engines[@]}"; do excludes+=(--exclude "dettivo-engine-$ggml"); done
DETTIVO_PACKAGE=1 cargo build --workspace "${excludes[@]}" --release --bins --message-format=json-render-diagnostics >"$build_messages"
target="${CARGO_TARGET_DIR:-target}/release"
for bin in dettivod dettivo dettivo-mcp dettivo-qa; do
  install -m 755 "$target/$bin" "$stage/usr/bin/$bin"
done
install -m 755 "$target/dettivo-engine-diarize" "$stage/usr/lib/dettivo/engines/dettivo-engine-diarize"
# The cleanup tagger (ADR 0110) loads the libonnxruntime.so staged below.
install -m 755 "$target/dettivo-engine-cleanup" "$stage/usr/lib/dettivo/engines/dettivo-engine-cleanup"
for ggml in "${ggml_engines[@]}"; do
  install -m 755 "$prebuilt/dettivo-engine-$ggml" "$stage/usr/lib/dettivo/engines/dettivo-engine-$ggml"
done

# The diarization engines link their C APIs dynamically and find them beside
# themselves ($ORIGIN, ADR 0035, ADR 0073): sherpa-onnx's two libraries from
# where its build script unpacked the pinned release, NeMo-Speech.cpp's two
# from where its build script built them.
stage_libraries sherpa-onnx-sys "$stage/usr/lib/dettivo/engines" libsherpa-onnx-c-api.so libonnxruntime.so
for library in "${nemo_libraries[@]}"; do
  install -m 755 "$prebuilt/$library" "$stage/usr/lib/dettivo/engines/$library"
done

qt_build="${DETTIVO_QT_BUILD_DIR:-build/qt-release}"
cmake -S qt -B "$qt_build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_INSTALL_LIBDIR=lib
cmake --build "$qt_build"
DESTDIR="$stage" cmake --install "$qt_build"

install -Dm644 LICENSE "$stage/usr/share/licenses/dettivo/LICENSE"
install -Dm644 LICENSE "$stage/usr/share/licenses/dettivo-bin/LICENSE"
install -Dm644 NOTICE.md "$stage/usr/share/doc/dettivo/NOTICE.md"
cargo run --quiet --release -p dettivo-core --example print_config \
  >"$stage/usr/share/doc/dettivo/config.example.toml"

# The Omarchy plugin folder, as `dettivo setup omarchy` copies it into the
# shell's plugin directory (docs/omarchy.md).
mkdir -p "$stage/usr/share/dettivo/omarchy"
cp -R omarchy/. "$stage/usr/share/dettivo/omarchy/"

install -Dm644 -t "$stage/usr/lib/systemd/user" \
  systemd/user/dettivod.socket systemd/user/dettivod.service systemd/user/dettivo-osd.service
install -Dm644 packaging/systemd/90-dettivo.preset "$stage/usr/lib/systemd/user-preset/90-dettivo.preset"

# Shell completions come from the binary that ships, so they never drift.
install -d "$stage/usr/share/bash-completion/completions" "$stage/usr/share/zsh/site-functions" \
  "$stage/usr/share/fish/vendor_completions.d"
"$target/dettivo" completions bash >"$stage/usr/share/bash-completion/completions/dettivo"
"$target/dettivo" completions zsh >"$stage/usr/share/zsh/site-functions/_dettivo"
"$target/dettivo" completions fish >"$stage/usr/share/fish/vendor_completions.d/dettivo.fish"

# The six-bar mark at the sizes launchers ask for (scripts/packaging/render-icons.sh).
for size in 16 32 64 128; do
  install -Dm644 "packaging/icons/dettivo-${size}.png" "$stage/usr/share/icons/hicolor/${size}x${size}/apps/dettivo.png"
done

scripts/packaging/check-manifest.sh "$stage"

archive SHA256SUMS
