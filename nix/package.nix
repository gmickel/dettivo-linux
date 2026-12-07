# Dettivo from source: the daemon, the CLI, the engines with ggml's Vulkan
# backend and the Qt apps, laid out as packaging/manifest.txt lists them
# under $out instead of /usr (ADR 0114). The build mirrors scripts/package.sh;
# the manifest check at the end of the install keeps the two in step.
{
  lib,
  stdenv,
  rustPlatform,
  cargo,
  rustc,
  fetchurl,
  linkFarm,
  cmake,
  ninja,
  pkg-config,
  jq,
  libarchive,
  shaderc,
  vulkan-headers,
  vulkan-loader,
  qt6,
  kdePackages,
  tomlplusplus,
  pipewire,
  wayland,
  libxkbcommon,
  oniguruma,
  autoPatchelfHook,
  rev ? "unknown",
}:

let
  sources = lib.importJSON ./sources.json;
  fetch = s: fetchurl { inherit (s) url sha256; };
  # The -sys build scripts copy a pinned download from here, named by its
  # checksum, before they would reach for the network.
  sourceCache = linkFarm "dettivo-source-cache" (
    map (s: {
      name = s.sha256;
      path = fetch s;
    }) sources.source_cache
  );
  # sherpa-onnx's CMake looks for the archives it pins in ~/Downloads.
  sherpaDownloads = linkFarm "sherpa-onnx-downloads" (
    map (s: {
      name = s.file;
      path = fetch s;
    }) sources.sherpa_onnx_downloads
  );
  cargoToml = lib.importTOML ../Cargo.toml;
  ggmlEngines = [
    "whisper"
    "parakeet"
    "llm"
    "nemotron"
  ];
  qtApps = [
    "dettivo-app"
    "dettivo-bar"
    "dettivo-insert-target"
    "dettivo-osd"
    "dettivo-sheet"
  ];
in
stdenv.mkDerivation {
  pname = "dettivo";
  inherit (cargoToml.workspace.package) version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../.cargo
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../tools
      ../third_party
      ../qt
      ../systemd
      ../packaging
      ../omarchy
      ../scripts/packaging/check-manifest.sh
      ../LICENSE
      ../NOTICE.md
    ];
  };

  cargoDeps = rustPlatform.importCargoLock { lockFile = ../Cargo.lock; };

  nativeBuildInputs = [
    rustPlatform.cargoSetupHook
    rustPlatform.bindgenHook
    cargo
    rustc
    cmake
    ninja
    pkg-config
    jq
    libarchive
    shaderc
    qt6.wrapQtAppsHook
    autoPatchelfHook
  ];

  buildInputs = [
    qt6.qtbase
    qt6.qtdeclarative
    qt6.qtsvg
    qt6.qtwayland
    qt6.qtmultimedia
    kdePackages.layer-shell-qt
    tomlplusplus
    pipewire
    wayland
    libxkbcommon
    # jq's setup hook makes onig_sys link the system oniguruma.
    oniguruma
    vulkan-headers
    vulkan-loader
    # autoPatchelfHook points the prebuilt ONNX Runtime at the C++ runtime.
    (lib.getLib stdenv.cc.cc)
  ];

  # The phases below run CMake and Ninja themselves.
  dontUseCmakeConfigure = true;
  dontUseNinjaBuild = true;
  dontUseNinjaInstall = true;
  dontUseNinjaCheck = true;
  # Only the Qt apps get the Qt wrapper; the daemon and the CLI stay the
  # binaries the systemd units and the desktop portal see.
  dontWrapQtApps = true;

  env = {
    DETTIVO_PACKAGE = "1";
    DETTIVO_GIT_SHA = rev;
    DETTIVO_SOURCE_CACHE = "${sourceCache}";
    DETTIVO_ENGINE_DIR = "${placeholder "out"}/lib/dettivo/engines";
  };

  buildPhase = ''
    runHook preBuild
    export HOME="$TMPDIR/home"
    mkdir -p "$HOME/Downloads"
    cp ${sherpaDownloads}/* "$HOME/Downloads/"
    export CARGO_BUILD_JOBS="$NIX_BUILD_CORES" CMAKE_BUILD_PARALLEL_LEVEL="$NIX_BUILD_CORES"

    # cargo_build <messages> <args>...: a release build of the binaries with
    # its build-script messages kept, as scripts/package.sh builds.
    cargo_build() {
      local messages="$1"
      shift
      cargo build --frozen --release --bins --message-format=json-render-diagnostics "$@" >"$messages"
    }
    # out_lib <messages> <crate>: the libraries the crate's build script left.
    out_lib() {
      jq -er -s --arg crate "$2" '[.[] | select(.reason == "build-script-executed" and (.package_id | test("[/#]" + $crate + "[@#]"))) | .out_dir] | unique | if length == 1 then .[0] + "/lib" else error("expected one \($crate) OUT_DIR") end' "$1"
    }

    # One ggml engine per cargo build, on Vulkan (ADR 0079).
    mkdir -p engines
    for ggml in ${lib.escapeShellArgs ggmlEngines}; do
      cargo_build "$TMPDIR/$ggml.json" -p "dettivo-engine-$ggml" --features "dettivo-engine-$ggml/vulkan"
      install -m 755 "target/release/dettivo-engine-$ggml" engines/
    done
    nemo="$(out_lib "$TMPDIR/nemotron.json" nemo-speech-cpp-sys)"
    install -m 755 "$nemo/libnemo_speech_asr_c.so.1" "$nemo/libnemo_speech_asr.so" engines/

    excludes=()
    for ggml in ${lib.escapeShellArgs ggmlEngines}; do excludes+=(--exclude "dettivo-engine-$ggml"); done
    cargo_build "$TMPDIR/workspace.json" --workspace "''${excludes[@]}"
    sherpa="$(out_lib "$TMPDIR/workspace.json" sherpa-onnx-sys)"
    install -m 755 "$sherpa/libsherpa-onnx-c-api.so" "$sherpa/libonnxruntime.so" engines/
    install -m 755 target/release/dettivo-engine-diarize target/release/dettivo-engine-cleanup engines/
    cargo build --frozen --release -p dettivo-core --example print_config

    # GNUInstallDirs would pick lib64 outside a distribution it knows.
    cmake -S qt -B build/qt -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$out" \
      -DCMAKE_INSTALL_LIBDIR=lib
    cmake --build build/qt
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    cmake --install build/qt
    for bin in dettivod dettivo dettivo-mcp dettivo-qa; do
      install -Dm755 "target/release/$bin" "$out/bin/$bin"
    done
    install -Dm755 -t "$out/lib/dettivo/engines" engines/*

    install -Dm644 LICENSE "$out/share/licenses/dettivo/LICENSE"
    install -Dm644 LICENSE "$out/share/licenses/dettivo-bin/LICENSE"
    install -Dm644 NOTICE.md "$out/share/doc/dettivo/NOTICE.md"
    target/release/examples/print_config >"$out/share/doc/dettivo/config.example.toml"
    mkdir -p "$out/share/dettivo/omarchy"
    cp -r omarchy/. "$out/share/dettivo/omarchy/"

    install -Dm644 -t "$out/lib/systemd/user" \
      systemd/user/dettivod.socket systemd/user/dettivod.service systemd/user/dettivo-osd.service
    substituteInPlace "$out"/lib/systemd/user/*.service --replace-fail /usr/bin/ "$out/bin/"
    install -Dm644 packaging/systemd/90-dettivo.preset "$out/lib/systemd/user-preset/90-dettivo.preset"

    install -d "$out/share/bash-completion/completions" "$out/share/zsh/site-functions" \
      "$out/share/fish/vendor_completions.d"
    "$out/bin/dettivo" completions bash >"$out/share/bash-completion/completions/dettivo"
    "$out/bin/dettivo" completions zsh >"$out/share/zsh/site-functions/_dettivo"
    "$out/bin/dettivo" completions fish >"$out/share/fish/vendor_completions.d/dettivo.fish"
    for size in 16 32 64 128; do
      install -Dm644 "packaging/icons/dettivo-''${size}.png" "$out/share/icons/hicolor/''${size}x''${size}/apps/dettivo.png"
    done

    # The same files as the pacman package, checked against its manifest
    # through a usr/ view of $out.
    mkdir "$TMPDIR/manifest"
    cp -as "$out" "$TMPDIR/manifest/usr"
    bash scripts/packaging/check-manifest.sh "$TMPDIR/manifest"
    runHook postInstall
  '';

  postFixup = ''
    for app in ${lib.escapeShellArgs qtApps}; do
      wrapQtApp "$out/bin/$app"
    done
  '';

  meta = {
    description = "Local dictation and meeting transcription for Wayland desktops";
    homepage = "https://github.com/gmickel/dettivo-linux";
    license = lib.licenses.gpl3Plus;
    platforms = [ "x86_64-linux" ];
    mainProgram = "dettivo";
  };
}
