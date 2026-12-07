#!/bin/sh
# Install Dettivo for Linux from its signed package repository, so the
# system's package manager keeps it updated (docs/install.md, ADR 0113).
#
#   curl -fsSL https://raw.githubusercontent.com/gmickel/dettivo-linux/main/install.sh | sh
#   sh install.sh --dry-run     fetch and check the key, print the plan, change nothing
#   sh install.sh --yes         run the plan without asking
#
# It detects the distribution from /etc/os-release, downloads the
# repository's key and checks that it is Dettivo's release key, then shows
# the repository block and every command it will run as root and asks
# once before running them through sudo. It never builds from source.
# Without a terminal to ask on, and without --yes, it changes nothing.
# Supported on x86_64 with Qt 6.8 or newer: Arch Linux (and Omarchy / Arch
# derivatives), Debian 13, Ubuntu 26.04 LTS, Fedora and openSUSE Tumbleweed.
# Others are refused with the reason.
#
# For tests and mirrors: DETTIVO_PKG_BASE, DETTIVO_INSTALL_KEY_FINGERPRINT,
# DETTIVO_OS_RELEASE, DETTIVO_PACMAN_CONF, DETTIVO_APT_SOURCES,
# DETTIVO_APT_KEYRING, DETTIVO_DNF_REPO, DETTIVO_ZYPP_REPO, DETTIVO_ARCH
# and DETTIVO_QT_VERSION override what the script reads.
set -eu

BASE="${DETTIVO_PKG_BASE:-https://pkg.dettivo.dev}"
FINGERPRINT="${DETTIVO_INSTALL_KEY_FINGERPRINT:-1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB}"
OS_RELEASE="${DETTIVO_OS_RELEASE:-/etc/os-release}"
PACMAN_CONF="${DETTIVO_PACMAN_CONF:-/etc/pacman.conf}"
APT_SOURCES="${DETTIVO_APT_SOURCES:-/etc/apt/sources.list.d/dettivo.sources}"
APT_KEYRING="${DETTIVO_APT_KEYRING:-/usr/share/keyrings/dettivo-archive-keyring.gpg}"
DNF_REPO="${DETTIVO_DNF_REPO:-/etc/yum.repos.d/dettivo.repo}"
ZYPP_REPO="${DETTIVO_ZYPP_REPO:-/etc/zypp/repos.d/dettivo.repo}"
ARCH="${DETTIVO_ARCH:-$(uname -m)}"
DOCS="https://github.com/gmickel/dettivo-linux/blob/main/docs/install.md"

dry_run=0
yes=0
for arg in "$@"; do
    case "$arg" in
        --dry-run) dry_run=1 ;;
        --yes | -y) yes=1 ;;
        -h | --help) echo "usage: install.sh [--dry-run] [--yes]; see $DOCS"; exit 0 ;;
        *) echo "install.sh: unknown option $arg (--dry-run, --yes)" >&2; exit 2 ;;
    esac
done

say() { printf '%s\n' "$*" >&2; }
refuse() { say "install.sh: $*"; say "See $DOCS"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || refuse "$1 is not installed; $2"; }

# One field of os-release, read without executing the file.
field() {
    [ -r "$OS_RELEASE" ] || return 0
    sed -n "s/^$1=//p" "$OS_RELEASE" | head -n 1 | tr -d "\"'"
}

# Whether version a.b[.c] is at least c.d.
at_least() {
    awk -v have="$1" -v want="$2" 'BEGIN { split(have, h, "."); split(want, w, "."); exit !((h[1] + 0 > w[1] + 0) || (h[1] + 0 == w[1] + 0 && h[2] + 0 >= w[2] + 0)) }'
}

# Check an existing INI-style RPM repo file (DNF or zypper) for exact baseurl,
# gpgcheck=1, repo_gpgcheck=1, and gpgkey=$BASE/KEY.gpg.
check_rpm_repo() {
    repo_file="$1"
    want_url="$2"
    want_url_arch="$3"
    got_url="$(sed -n 's/^[[:space:]]*baseurl[[:space:]]*=[[:space:]]*//p' "$repo_file" | tr -d '[:space:]')"
    if [ "$got_url" != "$want_url" ] && [ "$got_url" != "$want_url_arch" ]; then
        refuse "$repo_file points to ${got_url:-nothing}, not $want_url. Remove or fix that file, then run this again."
    fi
    grep -Eq '^[[:space:]]*gpgcheck[[:space:]]*=[[:space:]]*1[[:space:]]*$' "$repo_file" ||
        refuse "$repo_file does not set gpgcheck=1. Fix that file, then run this again."
    grep -Eq '^[[:space:]]*repo_gpgcheck[[:space:]]*=[[:space:]]*1[[:space:]]*$' "$repo_file" ||
        refuse "$repo_file does not set repo_gpgcheck=1. Fix that file, then run this again."
    got_key="$(sed -n 's/^[[:space:]]*gpgkey[[:space:]]*=[[:space:]]*//p' "$repo_file" | tr -d '[:space:]')"
    [ "$got_key" = "$BASE/KEY.gpg" ] ||
        refuse "$repo_file sets gpgkey=${got_key:-unset}, not $BASE/KEY.gpg. Fix that file, then run this again."
}

[ "$ARCH" = x86_64 ] || refuse "Dettivo's packages are built for x86_64; $ARCH is not supported yet."
[ -r "$OS_RELEASE" ] || refuse "$OS_RELEASE is missing, so the distribution is unknown."
id="$(field ID)"
like="$(field ID_LIKE)"
version="$(field VERSION_ID)"
name="$(field PRETTY_NAME)"
name="${name:-$id}"

family=""
deb_distro=""
deb_suite=""
rpm_distro=""

# Dettivo needs Qt 6.8 or newer (ADR 0013). Distributions whose Qt is older are
# refused for good; supported distributions map to their signed repository.
case " $id $like " in
    *" arch "*)
        family="arch" ;;
    *" nixos "*)
        refuse "$name is not supported by this script; use the Nix flake (see $DOCS)." ;;
    *" ubuntu "*)
        if ! at_least "${version:-0}" 25.04; then
            refuse "$name ships a Qt older than 6.8, which Dettivo needs; Ubuntu 26.04 LTS or newer is supported."
        fi
        if ! at_least "${version:-0}" 26.04; then
            refuse "Dettivo's Ubuntu packages target Ubuntu 26.04 LTS (resolute) or newer; $name is not supported."
        fi
        family="deb"
        deb_distro="ubuntu-26.04"
        deb_suite="resolute" ;;
    *" debian "*)
        if ! at_least "${version:-0}" 13; then
            refuse "$name ships a Qt older than 6.8, which Dettivo needs; Debian 13 (trixie) or newer is supported."
        fi
        family="deb"
        deb_distro="debian-13"
        deb_suite="trixie" ;;
    *" fedora "*)
        family="dnf"
        rpm_distro="fedora" ;;
    *" opensuse-tumbleweed "*)
        family="zypper"
        rpm_distro="opensuse" ;;
    *" suse "* | *" opensuse "*)
        refuse "$name is not supported; openSUSE Tumbleweed (Qt 6.8 or newer) is supported." ;;
    *)
        refuse "$name is not supported: Dettivo publishes packages for Arch Linux, Debian 13, Ubuntu 26.04 LTS, Fedora and openSUSE Tumbleweed." ;;
esac

need curl "install curl with your package manager"
need gpg "install gnupg with your package manager"

# Check Qt >= 6.8 from the distribution's package manager (or DETTIVO_QT_VERSION in tests).
qt="${DETTIVO_QT_VERSION:-}"
case "$family" in
    arch)
        need pacman-conf "this is not an Arch system"
        if [ -z "$qt" ] && command -v pacman >/dev/null 2>&1; then
            qt="$(LC_ALL=C pacman -Si qt6-base 2>/dev/null | awk '$1 == "Version" { print $3; exit }')"
            if [ -z "$qt" ]; then
                qt="$(LC_ALL=C pacman -Q qt6-base 2>/dev/null | awk '{ print $2; exit }')"
            fi
        fi
        [ -n "$qt" ] || refuse "pacman does not say which Qt it offers; update the package databases with sudo pacman -Syu, then run this again."
        ;;
    deb)
        if [ -z "$qt" ] && command -v apt-cache >/dev/null 2>&1; then
            qt="$(LC_ALL=C apt-cache policy libqt6core6t64 2>/dev/null | awk '$1 == "Candidate:" && $2 != "(none)" { print $2; exit }')"
            if [ -z "$qt" ] && command -v dpkg-query >/dev/null 2>&1; then
                qt="$(LC_ALL=C dpkg-query -W -f='${Version}\n' libqt6core6t64 2>/dev/null || true)"
            fi
        fi
        [ -n "$qt" ] || refuse "apt does not say which Qt it offers; run sudo apt-get update, then run this again."
        ;;
    dnf)
        if [ -z "$qt" ] && command -v dnf >/dev/null 2>&1; then
            qt="$(LC_ALL=C dnf -q repoquery --latest-limit=1 --qf '%{version}\n' qt6-qtbase 2>/dev/null | head -n 1 || true)"
        fi
        if [ -z "$qt" ] && command -v rpm >/dev/null 2>&1; then
            qt="$(LC_ALL=C rpm -q --qf '%{VERSION}\n' qt6-qtbase 2>/dev/null | head -n 1 || true)"
        fi
        [ -n "$qt" ] || refuse "dnf does not say which Qt it offers; run sudo dnf makecache, then run this again."
        ;;
    zypper)
        if [ -z "$qt" ] && command -v zypper >/dev/null 2>&1; then
            qt="$(LC_ALL=C zypper -q info libQt6Core6 2>/dev/null | awk -F: '/^Version/ { gsub(/ /, "", $2); print $2; exit }')"
        fi
        if [ -z "$qt" ] && command -v rpm >/dev/null 2>&1; then
            qt="$(LC_ALL=C rpm -q --qf '%{VERSION}\n' libQt6Core6 2>/dev/null | head -n 1 || true)"
        fi
        [ -n "$qt" ] || refuse "zypper does not say which Qt it offers; run sudo zypper refresh, then run this again."
        ;;
esac
qt="${qt#*:}"
qt_clean="$(printf '%s' "$qt" | sed 's/[-+~].*//')"
at_least "$qt_clean" 6.8 || refuse "$name offers Qt $qt_clean; Dettivo needs Qt 6.8 or newer."

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT INT TERM
key="$work/KEY.gpg"
say "Fetching the signing key from $BASE/KEY.gpg"
curl -fsSL --retry 3 -o "$key" "$BASE/KEY.gpg" || refuse "$BASE/KEY.gpg did not download."
mkdir -m 700 "$work/gnupg"
listing="$(gpg --homedir "$work/gnupg" --with-colons --show-keys "$key" 2>/dev/null || true)"
keys="$(printf '%s\n' "$listing" | grep -c '^pub:' || true)"
have="$(printf '%s\n' "$listing" | awk -F: '$1 == "fpr" { print $10; exit }')"
[ "$keys" = 1 ] || refuse "$BASE/KEY.gpg holds $keys keys, not just Dettivo's release key. Nothing was changed."
[ "$have" = "$FINGERPRINT" ] || refuse "the key at $BASE/KEY.gpg is ${have:-not a key}, not Dettivo's release key $FINGERPRINT. Nothing was changed."
say "The key is Dettivo's release key ($FINGERPRINT)."

prefix=""
if [ "$(id -u)" != 0 ]; then
    prefix="sudo "
fi

configured=0
case "$family" in
    arch)
        server="$BASE/arch/\$arch"
        if [ -r "$PACMAN_CONF" ] && pacman-conf --config "$PACMAN_CONF" --repo-list 2>/dev/null | grep -qx dettivo; then
            servers="$(pacman-conf --config "$PACMAN_CONF" --repo dettivo Server 2>/dev/null || true)"
            others="$(printf '%s\n' "$servers" | grep -vxF "$BASE/arch/$ARCH" || true)"
            if [ -z "$servers" ] || [ -n "$others" ]; then
                refuse "$PACMAN_CONF already has a [dettivo] repository at $(printf '%s' "${others:-no server}" | tr '\n' ' '), not $server. Remove that entry, then run this again."
            fi
            have_sig="$(pacman-conf --config "$PACMAN_CONF" --repo dettivo SigLevel 2>/dev/null | tr '\n' ' ')"
            if [ -z "${have_sig% }" ]; then
                have_sig="$(pacman-conf --config "$PACMAN_CONF" SigLevel 2>/dev/null | tr '\n' ' ')"
            fi
            for need_level in PackageRequired PackageTrustedOnly DatabaseRequired DatabaseTrustedOnly; do
                case " $have_sig " in
                    *" $need_level "*) ;;
                    *) refuse "$PACMAN_CONF's [dettivo] repository has SigLevel ${have_sig:-unset}, without $need_level; Dettivo's needs SigLevel = Required DatabaseRequired TrustedOnly. Fix that entry, then run this again." ;;
                esac
            done
            configured=1
        fi
        noconfirm=""
        [ "$yes" = 1 ] && noconfirm=" --noconfirm"
        say ""
        if [ "$configured" = 1 ]; then
            say "$PACMAN_CONF already lists the signed [dettivo] repository."
        else
            say "This adds the signed [dettivo] repository to $PACMAN_CONF:"
            say ""
            say "[dettivo]"
            say "SigLevel = Required DatabaseRequired TrustedOnly"
            say "Server = $server"
        fi
        say ""
        say "These commands run as root:"
        say "  ${prefix}pacman-key --add KEY.gpg          # the key checked above"
        say "  ${prefix}pacman-key --lsign-key $FINGERPRINT"
        [ "$configured" = 0 ] && say "  ${prefix}tee -a $PACMAN_CONF             # the block above"
        say "  ${prefix}pacman -Syu --needed${noconfirm} dettivo/dettivo-bin"
        say ""
        ;;
    deb)
        deb_uri="$BASE/deb/$deb_distro"
        if [ -r "$APT_SOURCES" ]; then
            got_uri="$(sed -n 's/^URIs:[[:space:]]*//p' "$APT_SOURCES" | tr -d '[:space:]')"
            got_suite="$(sed -n 's/^Suites:[[:space:]]*//p' "$APT_SOURCES" | tr -d '[:space:]')"
            got_signed="$(sed -n 's/^Signed-By:[[:space:]]*//p' "$APT_SOURCES" | tr -d '[:space:]')"
            [ "$got_uri" = "$deb_uri" ] ||
                refuse "$APT_SOURCES points to ${got_uri:-nothing}, not $deb_uri. Remove or fix that file, then run this again."
            [ "$got_suite" = "$deb_suite" ] ||
                refuse "$APT_SOURCES uses suite ${got_suite:-unset}, not $deb_suite. Remove or fix that file, then run this again."
            [ "$got_signed" = "$APT_KEYRING" ] ||
                refuse "$APT_SOURCES sets Signed-By to ${got_signed:-unset}, not $APT_KEYRING. Remove or fix that file, then run this again."
            configured=1
        fi
        apt_yes=""
        [ "$yes" = 1 ] && apt_yes=" -y"
        say ""
        if [ "$configured" = 1 ]; then
            say "$APT_SOURCES already lists the signed Dettivo repository."
        else
            say "This writes the signed Dettivo repository to $APT_SOURCES:"
            say ""
            say "Types: deb"
            say "URIs: $deb_uri"
            say "Suites: $deb_suite"
            say "Components: main"
            say "Architectures: amd64"
            say "Signed-By: $APT_KEYRING"
        fi
        say ""
        say "These commands run as root:"
        say "  ${prefix}install -Dm644 KEY.gpg(dearmored) $APT_KEYRING"
        [ "$configured" = 0 ] && say "  ${prefix}install -Dm644 dettivo.sources $APT_SOURCES"
        say "  ${prefix}apt-get update"
        say "  ${prefix}apt-get install${apt_yes} dettivo"
        say ""
        ;;
    dnf)
        rpm_url="$BASE/rpm/$rpm_distro/\$basearch"
        if [ -r "$DNF_REPO" ]; then
            check_rpm_repo "$DNF_REPO" "$rpm_url" "$BASE/rpm/$rpm_distro/$ARCH"
            configured=1
        fi
        dnf_yes=""
        [ "$yes" = 1 ] && dnf_yes=" -y"
        say ""
        if [ "$configured" = 1 ]; then
            say "$DNF_REPO already lists the signed [dettivo] repository."
        else
            say "This writes the signed [dettivo] repository to $DNF_REPO:"
            say ""
            say "[dettivo]"
            say "name=Dettivo for Linux"
            say "baseurl=$rpm_url"
            say "enabled=1"
            say "gpgcheck=1"
            say "repo_gpgcheck=1"
            say "gpgkey=$BASE/KEY.gpg"
        fi
        say ""
        say "These commands run as root:"
        say "  ${prefix}rpm --import KEY.gpg              # the key checked above"
        [ "$configured" = 0 ] && say "  ${prefix}install -Dm644 dettivo.repo $DNF_REPO"
        say "  ${prefix}dnf${dnf_yes} --refresh install dettivo"
        say ""
        ;;
    zypper)
        rpm_url="$BASE/rpm/$rpm_distro/\$basearch"
        if [ -r "$ZYPP_REPO" ]; then
            check_rpm_repo "$ZYPP_REPO" "$rpm_url" "$BASE/rpm/$rpm_distro/$ARCH"
            configured=1
        fi
        zypper_yes=""
        [ "$yes" = 1 ] && zypper_yes=" --non-interactive"
        say ""
        if [ "$configured" = 1 ]; then
            say "$ZYPP_REPO already lists the signed [dettivo] repository."
        else
            say "This writes the signed [dettivo] repository to $ZYPP_REPO:"
            say ""
            say "[dettivo]"
            say "name=Dettivo for Linux"
            say "baseurl=$rpm_url"
            say "enabled=1"
            say "autorefresh=1"
            say "gpgcheck=1"
            say "repo_gpgcheck=1"
            say "gpgkey=$BASE/KEY.gpg"
        fi
        say ""
        say "These commands run as root:"
        say "  ${prefix}rpm --import KEY.gpg              # the key checked above"
        [ "$configured" = 0 ] && say "  ${prefix}install -Dm644 dettivo.repo $ZYPP_REPO"
        say "  ${prefix}zypper${zypper_yes} refresh dettivo"
        say "  ${prefix}zypper${zypper_yes} install --from dettivo dettivo"
        say ""
        ;;
esac

if [ "$dry_run" = 1 ]; then
    say "Dry run: nothing was changed."
    exit 0
fi
if [ -n "$prefix" ]; then
    need sudo "run this script as root instead"
fi

# Input for the commands themselves (package manager prompts): the terminal
# when there is one, since a piped script's stdin is the script.
input=/dev/null
if (exec </dev/tty) 2>/dev/null; then
    input=/dev/tty
fi
if [ "$yes" = 0 ]; then
    if [ "$input" = /dev/null ]; then
        say "No terminal to ask on: run this again with --yes, or follow the steps by hand in $DOCS#from-the-signed-repository"
        exit 1
    fi
    printf 'Run them now? [y/N] ' >&2
    read -r answer </dev/tty || answer=""
    case "$answer" in
        y | Y | yes | YES) ;;
        *) say "Nothing was changed."; exit 1 ;;
    esac
fi

as_root() {
    if [ -n "$prefix" ]; then
        sudo "$@"
    else
        "$@"
    fi
}
step() { # step <shown> <command...>
    say "+ $1"
    shift
    "$@" <"$input" || refuse "\"$*\" failed; the steps before it ran."
}

case "$family" in
    arch)
        step "${prefix}pacman-key --add KEY.gpg" as_root pacman-key --add "$key"
        step "${prefix}pacman-key --lsign-key $FINGERPRINT" as_root pacman-key --lsign-key "$FINGERPRINT"
        if [ "$configured" = 0 ]; then
            say "+ ${prefix}tee -a $PACMAN_CONF"
            printf '\n[dettivo]\nSigLevel = Required DatabaseRequired TrustedOnly\nServer = %s\n' "$server" |
                as_root tee -a "$PACMAN_CONF" >/dev/null || refuse "appending to $PACMAN_CONF failed; the key steps before it ran."
        fi
        if [ "$yes" = 1 ]; then
            step "${prefix}pacman -Syu --needed --noconfirm dettivo/dettivo-bin" as_root pacman -Syu --needed --noconfirm dettivo/dettivo-bin
        else
            step "${prefix}pacman -Syu --needed dettivo/dettivo-bin" as_root pacman -Syu --needed dettivo/dettivo-bin
        fi
        say ""
        say "Dettivo is installed and pacman -Syu keeps it updated. In your session, once:"
        say "  systemctl --user enable --now dettivod.socket"
        say "  dettivo setup omarchy      # on Omarchy; dettivo setup hyprland on plain Hyprland"
        ;;
    deb)
        need apt-get "this does not look like an APT system"
        gpg --homedir "$work/gnupg" --dearmor -o "$work/dettivo.gpg" "$key" || refuse "could not dearmor KEY.gpg"
        step "${prefix}install -Dm644 KEY.gpg(dearmored) $APT_KEYRING" as_root install -Dm644 "$work/dettivo.gpg" "$APT_KEYRING"
        if [ "$configured" = 0 ]; then
            cat >"$work/dettivo.sources" <<EOF
Types: deb
URIs: $deb_uri
Suites: $deb_suite
Components: main
Architectures: amd64
Signed-By: $APT_KEYRING
EOF
            step "${prefix}install -Dm644 dettivo.sources $APT_SOURCES" as_root install -Dm644 "$work/dettivo.sources" "$APT_SOURCES"
        fi
        step "${prefix}apt-get update" as_root apt-get update
        if [ "$yes" = 1 ]; then
            step "${prefix}apt-get install -y dettivo" as_root apt-get install -y dettivo
        else
            step "${prefix}apt-get install dettivo" as_root apt-get install dettivo
        fi
        say ""
        say "Dettivo is installed and apt upgrade keeps it updated. In your session, once:"
        say "  systemctl --user enable --now dettivod.socket"
        say "  dettivo setup hyprland     # or sway / niri"
        ;;
    dnf)
        need dnf "this does not look like a DNF system"
        need rpm "rpm is required to import the signing key"
        step "${prefix}rpm --import KEY.gpg" as_root rpm --import "$key"
        if [ "$configured" = 0 ]; then
            cat >"$work/dettivo.repo" <<EOF
[dettivo]
name=Dettivo for Linux
baseurl=$rpm_url
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=$BASE/KEY.gpg
EOF
            step "${prefix}install -Dm644 dettivo.repo $DNF_REPO" as_root install -Dm644 "$work/dettivo.repo" "$DNF_REPO"
        fi
        if [ "$yes" = 1 ]; then
            step "${prefix}dnf -y --refresh install dettivo" as_root dnf -y --refresh install dettivo
        else
            step "${prefix}dnf --refresh install dettivo" as_root dnf --refresh install dettivo
        fi
        say ""
        say "Dettivo is installed and dnf upgrade keeps it updated. In your session, once:"
        say "  systemctl --user enable --now dettivod.socket"
        say "  dettivo setup hyprland     # or sway / niri"
        ;;
    zypper)
        need zypper "this does not look like a zypper system"
        need rpm "rpm is required to import the signing key"
        step "${prefix}rpm --import KEY.gpg" as_root rpm --import "$key"
        if [ "$configured" = 0 ]; then
            cat >"$work/dettivo.repo" <<EOF
[dettivo]
name=Dettivo for Linux
baseurl=$rpm_url
enabled=1
autorefresh=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=$BASE/KEY.gpg
EOF
            step "${prefix}install -Dm644 dettivo.repo $ZYPP_REPO" as_root install -Dm644 "$work/dettivo.repo" "$ZYPP_REPO"
        fi
        if [ "$yes" = 1 ]; then
            step "${prefix}zypper --non-interactive refresh dettivo" as_root zypper --non-interactive refresh dettivo
            step "${prefix}zypper --non-interactive install --from dettivo dettivo" as_root zypper --non-interactive install --from dettivo dettivo
        else
            step "${prefix}zypper refresh dettivo" as_root zypper refresh dettivo
            step "${prefix}zypper install --from dettivo dettivo" as_root zypper install --from dettivo dettivo
        fi
        say ""
        say "Dettivo is installed and zypper dup keeps it updated. In your session, once:"
        say "  systemctl --user enable --now dettivod.socket"
        say "  dettivo setup hyprland     # or sway / niri"
        ;;
esac
