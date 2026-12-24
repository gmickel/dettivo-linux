%global debug_package %{nil}
%define _build_id_links none
%define __brp_check_rpaths %{nil}
%define __brp_strip %{nil}
%define __brp_strip_comment_note %{nil}
%define __brp_strip_static_archive %{nil}
# Engine binaries load bundled libsherpa-onnx-c-api.so, libonnxruntime.so and
# libnemo_speech_asr*.so beside themselves via $ORIGIN; do not expose them as
# global system library provides. Exclude Dettivo's own private QML modules and
# optional Omarchy/Quickshell plugin files from automatic qt6qmlimport requires.
%global __provides_exclude_from ^/usr/lib/dettivo/(engines|qml)/.*\\.so.*$
%global __requires_exclude_from ^/usr/share/dettivo/omarchy/.*$
%global __requires_exclude ^(libsherpa-onnx-c-api\\.so|libonnxruntime\\.so|libnemo_speech_asr.*\\.so|libDettivo.*\\.so|qt6qmlimport\\((Dettivo|DettivoStyle)(\\.[^)]+)?\\)).*$

Name:           dettivo
Version:        0.6.2
Release:        %{?_dettivo_release}%{!?_dettivo_release:1%{?dist}}
Summary:        Speech workstation for Linux: dictation, meetings and history on local engines
License:        GPL-3.0-or-later
URL:            https://github.com/gmickel/dettivo-linux
ExclusiveArch:  x86_64

%if 0%{?suse_version}
Requires:       libQt6Core6 >= 6.8
Requires:       libQt6Qml6 >= 6.8
Requires:       libQt6Quick6 >= 6.8
Requires:       libQt6QuickControls2-6 >= 6.8
Requires:       libQt6Svg6 >= 6.8
Requires:       libQt6Multimedia6 >= 6.8
Requires:       qt6-declarative-imports >= 6.8
Requires:       qt6-wayland >= 6.8
Requires:       qt6-multimedia >= 6.8
Requires:       libLayerShellQtInterface6
Requires:       libtomlplusplus3
Requires:       libpipewire-0_3-0
Requires:       pipewire
Requires:       libvulkan1
Requires:       libglvnd
Requires:       libwayland-client0
Requires:       libxkbcommon0
Requires:       hicolor-icon-theme
%else
Requires:       qt6-qtbase >= 6.8
Requires:       qt6-qtdeclarative >= 6.8
Requires:       qt6-qtsvg >= 6.8
Requires:       qt6-qtwayland >= 6.8
Requires:       qt6-qtmultimedia >= 6.8
Requires:       layer-shell-qt
Requires:       tomlplusplus
Requires:       pipewire-libs
Requires:       pipewire
Requires:       vulkan-loader
Requires:       libglvnd-glx
Requires:       libwayland-client
Requires:       libxkbcommon
Requires:       hicolor-icon-theme
%endif

%description
Native Wayland speech workstation running local speech-to-text, diarization,
neural cleanup and optional language model engines out of process.
Requires Qt 6.8 or newer.

%install
test -d "%{_dettivo_stage}/usr"
cp -a "%{_dettivo_stage}/usr" "%{buildroot}/"

%files
/usr/bin/dettivo
/usr/bin/dettivo-app
/usr/bin/dettivo-bar
/usr/bin/dettivo-insert-target
/usr/bin/dettivo-mcp
/usr/bin/dettivo-osd
/usr/bin/dettivo-qa
/usr/bin/dettivo-sheet
/usr/bin/dettivod
/usr/lib/dettivo
/usr/lib/systemd/user/dettivo-osd.service
/usr/lib/systemd/user/dettivod.service
/usr/lib/systemd/user/dettivod.socket
/usr/lib/systemd/user-preset/90-dettivo.preset
/usr/share/applications/dettivo.desktop
/usr/share/bash-completion/completions/dettivo
/usr/share/dettivo
/usr/share/doc/dettivo
/usr/share/fish/vendor_completions.d/dettivo.fish
/usr/share/icons/hicolor/16x16/apps/dettivo.png
/usr/share/icons/hicolor/32x32/apps/dettivo.png
/usr/share/icons/hicolor/64x64/apps/dettivo.png
/usr/share/icons/hicolor/128x128/apps/dettivo.png
/usr/share/icons/hicolor/scalable/apps/dettivo.svg
/usr/share/licenses/dettivo
/usr/share/licenses/dettivo-bin
/usr/share/zsh/site-functions/_dettivo

%post
if [ "$1" -eq 1 ]; then
  cat <<'MSG'
Dettivo is installed. In your user session, once:
    systemctl --user enable --now dettivod.socket   # the daemon starts on the first request
    dettivo setup hyprland                          # the bindings on Hyprland (sway, niri likewise)
Models download on first run; `dettivo doctor` names what is missing.
MSG
elif [ "$1" -gt 1 ]; then
  cat <<'MSG'
Dettivo is updated; `systemctl --user restart dettivod.socket dettivod.service` picks up the new daemon.
MSG
fi

%changelog
* Thu Dec 24 2026 Gordon Mickel <gordon@mickel.tech> - 0.6.2-1
- Release 0.6.2.

* Mon Dec 21 2026 Gordon Mickel <gordon@mickel.tech> - 0.6.1-1
- Release 0.6.1.

* Tue Dec 08 2026 Gordon Mickel <gordon@mickel.tech> - 0.6.0-1
- Release 0.6.0.

* Mon Dec 07 2026 Gordon Mickel <gordon@mickel.tech> - 0.5.1-1
- Initial RPM package for Fedora and openSUSE Tumbleweed.
