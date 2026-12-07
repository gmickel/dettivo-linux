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
# Supported today: Arch Linux and distributions built on it, Omarchy
# included, on x86_64, with Qt 6.8 or newer. Others are refused with the
# reason.
#
# For tests and mirrors: DETTIVO_PKG_BASE (the repository host),
# DETTIVO_INSTALL_KEY_FINGERPRINT, DETTIVO_OS_RELEASE, DETTIVO_PACMAN_CONF,
# DETTIVO_ARCH and DETTIVO_QT_VERSION override what the script reads.
set -eu

BASE="${DETTIVO_PKG_BASE:-https://pkg.dettivo.dev}"
FINGERPRINT="${DETTIVO_INSTALL_KEY_FINGERPRINT:-1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB}"
OS_RELEASE="${DETTIVO_OS_RELEASE:-/etc/os-release}"
PACMAN_CONF="${DETTIVO_PACMAN_CONF:-/etc/pacman.conf}"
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

[ "$ARCH" = x86_64 ] || refuse "Dettivo's packages are built for x86_64; $ARCH is not supported yet."
[ -r "$OS_RELEASE" ] || refuse "$OS_RELEASE is missing, so the distribution is unknown."
id="$(field ID)"
like="$(field ID_LIKE)"
version="$(field VERSION_ID)"
name="$(field PRETTY_NAME)"
name="${name:-$id}"

# Dettivo needs Qt 6.8 or newer (ADR 0013). A distribution whose Qt is
# older is refused for good; one with a new enough Qt but no repository
# yet is refused until its packages are published. Each family gets its
# own branch here as its repository arrives.
case " $id $like " in
    *" arch "*) ;; # the signed pacman repository below
    *" nixos "*) refuse "on $name, install Dettivo from its Nix flake: nix --extra-experimental-features 'nix-command flakes' profile add github:gmickel/dettivo-linux (or add it to your system's flake, as the guide shows)." ;;
    *" ubuntu "*)
        if at_least "${version:-0}" 25.04; then
            refuse "Dettivo's packages for $name are not published yet; they are planned."
        fi
        refuse "$name ships a Qt older than 6.8, which Dettivo needs." ;;
    *" debian "*)
        if at_least "${version:-0}" 13; then
            refuse "Dettivo's packages for $name are not published yet; they are planned."
        fi
        refuse "$name ships a Qt older than 6.8, which Dettivo needs; Debian 13 or newer will be supported." ;;
    *" fedora "* | *" suse "* | *" opensuse "*)
        refuse "Dettivo's packages for $name are not published yet; they are planned." ;;
    *) refuse "$name is not supported: Dettivo publishes packages for Arch Linux and distributions built on it." ;;
esac

need curl "install curl with pacman"
need gpg "install gnupg with pacman"
need pacman-conf "this is not an Arch system"

# The Qt the distribution's repositories offer (an Arch derivative can
# lag behind Arch), else the one installed; with neither known, stop
# rather than guess.
qt="${DETTIVO_QT_VERSION:-}"
if [ -z "$qt" ] && command -v pacman >/dev/null 2>&1; then
    qt="$(LC_ALL=C pacman -Si qt6-base 2>/dev/null | awk '$1 == "Version" { print $3; exit }')"
    if [ -z "$qt" ]; then
        qt="$(LC_ALL=C pacman -Q qt6-base 2>/dev/null | awk '{ print $2; exit }')"
    fi
fi
[ -n "$qt" ] || refuse "pacman does not say which Qt it offers; update the package databases with sudo pacman -Syu, then run this again."
qt="${qt#*:}"
at_least "${qt%%-*}" 6.8 || refuse "$name offers Qt ${qt%%-*}; Dettivo needs Qt 6.8 or newer."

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

# The repository as pacman resolves its configuration, includes and all.
server="$BASE/arch/\$arch"
configured=0
if [ -r "$PACMAN_CONF" ] && pacman-conf --config "$PACMAN_CONF" --repo-list 2>/dev/null | grep -qx dettivo; then
    # Every server pacman would try must be Dettivo's.
    servers="$(pacman-conf --config "$PACMAN_CONF" --repo dettivo Server 2>/dev/null || true)"
    others="$(printf '%s\n' "$servers" | grep -vxF "$BASE/arch/$ARCH" || true)"
    if [ -z "$servers" ] || [ -n "$others" ]; then
        refuse "$PACMAN_CONF already has a [dettivo] repository at $(printf '%s' "${others:-no server}" | tr '\n' ' '), not $server. Remove that entry, then run this again."
    fi
    # The repository's own SigLevel, else the global one it inherits; it
    # must require signatures by trusted keys on packages and database.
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

prefix=""
if [ "$(id -u)" != 0 ]; then
    prefix="sudo "
fi
noconfirm=""
if [ "$yes" = 1 ]; then
    noconfirm=" --noconfirm"
fi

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
if [ "$configured" = 0 ]; then
    say "  ${prefix}tee -a $PACMAN_CONF             # the block above"
fi
say "  ${prefix}pacman -Syu --needed${noconfirm} dettivo/dettivo-bin"
say ""

if [ "$dry_run" = 1 ]; then
    say "Dry run: nothing was changed."
    exit 0
fi
if [ -n "$prefix" ]; then
    need sudo "run this script as root instead"
fi

# Input for the commands themselves (pacman's prompts): the terminal when
# there is one, since a piped script's stdin is the script. A subshell,
# because a failed redirection would end a POSIX shell.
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
