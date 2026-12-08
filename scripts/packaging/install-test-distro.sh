#!/usr/bin/env bash
# Clean-container install and runtime check for .deb and .rpm packages
# (ADR 0113): installs dettivo from a local signed APT, DNF or zypper
# repository (proving signature verification and runtime dependency
# resolution), verifies packaging/manifest.txt, dettivo --version, offscreen
# QML rendering, `dettivo --json doctor` and one mock-microphone dictation
# through the installed daemon.
#
# Usage: scripts/packaging/install-test-distro.sh \
#          --distro <debian-13|ubuntu-26.04|fedora|opensuse> \
#          --repo <repo-root-dir> --key <KEY.gpg> \
#          [--models <models-dir>] [--report <file>]
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fail() { echo "install-test-distro: $1" >&2; exit 1; }

distro=""
repo_dir=""
key_file=""
models="${XDG_DATA_HOME:-$HOME/.local/share}/dettivo/models"
report="$PWD/install-test-distro.json"
while [ $# -gt 0 ]; do
  case "$1" in
    --distro) distro="${2:?--distro needs a value}"; shift 2 ;;
    --repo) repo_dir="$(cd "${2:?--repo needs a dir}" && pwd)"; shift 2 ;;
    --key) key_file="${2:?--key needs a file}"; shift 2 ;;
    --models) models="$(cd "${2:?--models needs a dir}" && pwd)"; shift 2 ;;
    --report) report="$2"; shift 2 ;;
    *) fail "unknown option $1" ;;
  esac
done

case "$distro" in
  debian-13) family="deb"; suite="trixie" ;;
  ubuntu-26.04) family="deb"; suite="resolute" ;;
  fedora) family="dnf" ;;
  opensuse) family="zypper" ;;
  *) fail "--distro must be debian-13, ubuntu-26.04, fedora or opensuse" ;;
esac
[ -n "$repo_dir" ] && [ -d "$repo_dir" ] || fail "--repo is required"
[ -n "$key_file" ] && [ -f "$key_file" ] || fail "--key is required"
[ "$(id -u)" = 0 ] || fail "must run as root inside a clean distro container"

mkdir -p "$(dirname "$report")"
out="$(dirname "$report")/install-test-$distro"
mkdir -p "$out"
version="$(grep -m1 -E '^version = ' "$repo_root/Cargo.toml" | sed -E 's/version = "([^"]+)"/\1/')"

steps_json=()
failed=0
record() {
  local step="$1" status="$2" code="$3" detail="$4" escaped
  printf '%-6s %-22s %s\n' "$status" "$step" "$detail"
  escaped="${detail//\\/\\\\}"; escaped="${escaped//\"/\\\"}"; escaped="${escaped//$'\n'/ }"
  steps_json+=("{\"step\":\"$step\",\"status\":\"$status\",\"exit_code\":$code,\"detail\":\"$escaped\"}")
  [ "$status" = pass ] || failed=$((failed + 1))
  return 0
}
run() {
  local step="$1" detail="$2"; shift 2
  local log="$out/$step.log" code=0
  "$@" >"$log" 2>&1 || code=$?
  if [ "$code" -eq 0 ]; then
    record "$step" pass 0 "$detail"
  else
    record "$step" fail "$code" "$* exited $code; see $log: $(tail -n 3 "$log" | tr '\n' ' ')"
  fi
}

# 1. Configure signed repository and install dettivo via the distro package manager.
install_from_repo() {
  case "$family" in
    deb)
      (
        install -d -m 755 /usr/share/keyrings /etc/apt/sources.list.d || exit $?
        gpg --dearmor -o /usr/share/keyrings/dettivo-archive-keyring.gpg "$key_file" || exit $?
        chmod 644 /usr/share/keyrings/dettivo-archive-keyring.gpg || exit $?
        # APT's sandbox drops privileges to _apt when reading local file://
        # repositories; stage a world-readable copy so a 0700 parent directory
        # (such as mktemp -d) cannot block access.
        apt_repo="$(mktemp -d /tmp/dettivo-apt-repo.XXXXXX)" || exit $?
        trap 'rm -rf "$apt_repo" /etc/apt/sources.list.d/dettivo.sources' EXIT
        chmod 755 "$apt_repo" || exit $?
        cp -R "$repo_dir/deb/$distro" "$apt_repo/$distro" || exit $?
        chmod -R a+rX "$apt_repo" || exit $?
        cat >/etc/apt/sources.list.d/dettivo.sources <<EOF || exit $?
Types: deb
URIs: file://$apt_repo/$distro
Suites: $suite
Components: main
Architectures: amd64
Signed-By: /usr/share/keyrings/dettivo-archive-keyring.gpg
EOF
        DEBIAN_FRONTEND=noninteractive apt-get update || exit $?
        # Minimal Ubuntu container images ship /etc/dpkg/dpkg.cfg.d/excludes
        # (path-exclude=/usr/share/doc/*); re-include Dettivo's own doc files
        # so the manifest check verifies the full package payload on disk.
        DEBIAN_FRONTEND=noninteractive apt-get install -y \
          -o 'Dpkg::Options::=--path-include=/usr/share/doc/dettivo/*' \
          dettivo || exit $?
      )
      ;;
    dnf)
      rpm --import "$key_file"
      cat >/etc/yum.repos.d/dettivo.repo <<EOF
[dettivo]
name=Dettivo for Linux
baseurl=file://$repo_dir/rpm/fedora/\$basearch
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=file://$key_file
EOF
      dnf -y --refresh install dettivo
      ;;
    zypper)
      rpm --import "$key_file"
      cat >/etc/zypp/repos.d/dettivo.repo <<EOF
[dettivo]
name=Dettivo for Linux
baseurl=file://$repo_dir/rpm/opensuse/\$basearch
enabled=1
autorefresh=1
gpgcheck=1
repo_gpgcheck=1
pkg_gpgcheck=1
gpgkey=file://$key_file
EOF
      zypper --non-interactive --gpg-auto-import-keys refresh dettivo
      zypper --non-interactive install --from dettivo dettivo
      ;;
  esac
}
run install "installed dettivo from signed $distro repository" install_from_repo

# 2. Verify installed file list matches packaging/manifest.txt.
if [ "$family" = deb ]; then
  dpkg -L dettivo | while IFS= read -r p; do [ -f "$p" ] || [ -L "$p" ] && echo "dettivo $p"; done >"$out/files.list"
else
  rpm -ql --qf '[%{FILEMODES:perms} %{FILENAMES}\n]' dettivo | awk '$1 !~ /^d/ { print "dettivo " $2 }' >"$out/files.list"
fi
run files "installed file list matches packaging/manifest.txt" \
  "$repo_root/scripts/packaging/check-manifest.sh" --files "$out/files.list"

# 3. Verify CLI version.
got="$(dettivo --version 2>&1 || true)"
if [ -n "${DETTIVO_EXPECTED_GIT_SHA:-}" ]; then
  if [ "$got" = "dettivo $version ($DETTIVO_EXPECTED_GIT_SHA)" ]; then
    record version pass 0 "$got"
  else
    record version fail 1 "expected dettivo $version ($DETTIVO_EXPECTED_GIT_SHA), got '$got'"
  fi
else
  case "$got" in
    "dettivo $version ("*")") record version pass 0 "$got" ;;
    *) record version fail 1 "expected 'dettivo $version (<sha>)', got '$got'" ;;
  esac
fi

# 4. Verify Qt 6 offscreen render from installed QML module.
check_render() {
  local png="$out/home.png" magic size
  rm -f "$png"
  QT_QPA_PLATFORM=offscreen dettivo-app --render "$png" --sample --open home
  magic="$(head -c 4 "$png" 2>/dev/null | od -An -tx1 | tr -d ' \n')"
  size="$(stat -c %s "$png" 2>/dev/null || echo 0)"
  [ "$magic" = "89504e47" ] && [ "$size" -gt 10000 ]
}
run render "dettivo-app rendered Home offscreen" check_render

# 5. Verify all 6 engines print --help (proves $ORIGIN shared library resolution).
for e in whisper parakeet llm diarize nemotron cleanup; do
  run "engine_help_$e" "dettivo-engine-$e --help" "/usr/lib/dettivo/engines/dettivo-engine-$e" --help
done

# 6. Verify dettivo --json doctor and mock-microphone dictation through dettivod.
check_doctor_and_dictation() {
  local model="$models/whisper/tiny.en/ggml-tiny.en.bin" wav="$models/fixtures/jfk.wav"
  [ -f "$model" ] && [ -f "$wav" ] || { record dictation fail 1 "missing $model or $wav"; return; }
  local tmp="$out/daemon" run_dir sock cfg log
  run_dir="$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/dettivo-dist.XXXXXX")"
  mkdir -p "$tmp/data/dettivo" "$tmp/config" "$tmp/state"
  ln -sfn "$models" "$tmp/data/dettivo/models"
  sock="$run_dir/dettivo.sock"; cfg="$tmp/config.toml"; log="$tmp/dettivod.log"
  printf '[hotkeys]\nbackend = "none"\n[speech]\nmodel = "tiny.en"\n[dictation]\nlanguage = "en"\n' >"$cfg"

  env DETTIVO_QA_MODE=1 DETTIVO_QA_ALLOW_RELEASE=1 DETTIVO_FORCE_CPU=1 \
    DETTIVO_MOCK_MIC="$wav" DETTIVO_MOCK_INSERT=1 \
    XDG_DATA_HOME="$tmp/data" XDG_CONFIG_HOME="$tmp/config" XDG_STATE_HOME="$tmp/state" XDG_RUNTIME_DIR="$run_dir" \
    dettivod --socket "$sock" --config "$cfg" >"$log" 2>&1 &
  local pid=$!
  local cli=(dettivo --socket "$sock")
  for _ in $(seq 1 50); do
    "${cli[@]}" --quiet status ping 2>/dev/null && break
    sleep 0.2
  done
  if ! "${cli[@]}" --quiet status ping 2>/dev/null; then
    record doctor fail 1 "dettivod did not answer within 10s; see $log"
    record dictation fail 1 "skipped because dettivod did not start"
    kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; rm -rf "$run_dir"; return
  fi

  local events="$tmp/events.jsonl" timings="" events_pid=""
  "${cli[@]}" events --follow >"$events" 2>>"$tmp/cli.log" &
  events_pid=$!
  sleep 0.5
  "${cli[@]}" --quiet dictation start >>"$tmp/cli.log" 2>&1 || true
  # Allow up to ~180 s for cold Whisper CPU load and dictation on slow CI runners.
  for _ in $(seq 1 900); do
    timings="$(awk '$2 == "dictation.state" { print substr($0, index($0, "{")) }' "$events" \
      | jq -c 'select(.state == "idle" and .timings != null) | .timings' 2>/dev/null | head -n1 || true)"
    [ -n "$timings" ] && break
    sleep 0.2
  done
  kill "$events_pid" 2>/dev/null || true
  wait "$events_pid" 2>/dev/null || true

  local raw_text="" text="" doctor="" tier="" whisper_backend="" engine_count="0"
  raw_text="$("${cli[@]}" history latest 2>/dev/null || true)"
  text="$(printf '%s' "$raw_text" | tr '\n' ' ')"
  doctor="$("${cli[@]}" --json doctor 2>/dev/null || true)"
  printf '%s\n' "$doctor" >"$out/doctor.json"
  tier="$(jq -r '.tier.tier // empty' <<<"$doctor" 2>/dev/null || true)"
  whisper_backend="$(jq -r '.engines[] | select(.binary == "dettivo-engine-whisper") | .backend // empty' <<<"$doctor" 2>/dev/null || true)"
  engine_count="$(jq -r '.engines | length' <<<"$doctor" 2>/dev/null || echo 0)"
  case "$engine_count" in ''|*[!0-9]*) engine_count=0 ;; esac

  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  rm -rf "$run_dir"

  if [ "$tier" = cpu ] && [ "$whisper_backend" = cpu ] && [ "$engine_count" -ge 6 ]; then
    record doctor pass 0 "dettivo --json doctor reported tier=cpu, whisper=cpu, $engine_count engines"
  else
    record doctor fail 1 "doctor reported tier='${tier:-}', whisper='${whisper_backend:-}', engines=$engine_count"
  fi

  if [ -n "$timings" ] && grep -qi 'country' <<<"$text"; then
    record dictation pass 0 "mock-mic dictation reached history ($timings)"
  else
    record dictation fail 1 "dictation failed (timings='${timings:-none}', text='${text:-}')"
  fi
}
check_doctor_and_dictation

{
  echo "{"
  echo "  \"schema_version\": 1,"
  echo "  \"distro\": \"$distro\","
  echo "  \"version\": \"$version\","
  echo "  \"passed\": $([ "$failed" -eq 0 ] && echo true || echo false),"
  echo "  \"steps\": ["
  printf '    %s' "${steps_json[0]}"
  for s in "${steps_json[@]:1}"; do printf ',\n    %s' "$s"; done
  echo
  echo "  ]"
  echo "}"
} >"$report"

if [ "$failed" -ne 0 ]; then
  echo "install-test-distro: $failed step(s) failed; report $report" >&2
  exit 1
fi
echo "install-test-distro: every step passed ($distro); report $report"
