#!/bin/sh
# Install Dettivo for Linux from its signed package repository, so the
# system's package manager keeps it updated (docs/install.md, ADR 0113).
#
#   curl -fsSL https://pkg.dettivo.dev/install.sh | sh
#   sh install.sh --dry-run     print every command, run none
#   sh install.sh --yes         run the privileged commands without asking
#
# It detects the distribution from /etc/os-release and adds the matching
# repository after checking that the signing key's fingerprint is
# Dettivo's. It never builds from source. Every command that needs root is
# shown first and runs through sudo only after you agree, or with --yes;
# without a terminal to ask on it prints the commands and stops.
# Supported today: Arch Linux and distributions built on it, Omarchy
# included, on x86_64. Others are refused with the reason.
#
# For tests and mirrors: DETTIVO_PKG_BASE (the repository host),
# DETTIVO_INSTALL_KEY_FINGERPRINT, DETTIVO_OS_RELEASE, DETTIVO_PACMAN_CONF
# and DETTIVO_ARCH override what the script reads.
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
        -h | --help) sed -n '2,20p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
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

# Whether a version a.b is at least c.d.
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
# yet is refused until its packages are published.
case " $id $like " in
    *" arch "*) ;; # supported: the pacman repository below
    *" nixos "*) refuse "$name is not supported by this script; a Nix flake is planned." ;;
    *" ubuntu "*)
        if at_least "${version:-0}" 25.10; then
            refuse "Dettivo's packages for $name are not published yet; they are planned."
        fi
        refuse "$name ships a Qt older than 6.8, which Dettivo needs; Ubuntu 25.10 or newer will be supported." ;;
    *" debian "*)
        if at_least "${version:-0}" 13; then
            refuse "Dettivo's packages for $name are not published yet; they are planned."
        fi
        refuse "$name ships a Qt older than 6.8, which Dettivo needs; Debian 13 or newer will be supported." ;;
    *" fedora "* | *" suse "* | *" opensuse "*)
        refuse "Dettivo's packages for $name are not published yet; they are planned." ;;
    *) refuse "$name is not supported: Dettivo publishes packages for Arch Linux and distributions built on it." ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT INT TERM
need curl "install curl with your package manager"
need gpg "install gnupg with your package manager"
say "Fetching the signing key from $BASE/KEY.gpg"
curl -fsSL --retry 3 -o "$work/KEY.gpg" "$BASE/KEY.gpg" || refuse "$BASE/KEY.gpg did not download."
mkdir -m 700 "$work/gnupg"
have="$(gpg --homedir "$work/gnupg" --with-colons --show-keys "$work/KEY.gpg" 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')"
[ "$have" = "$FINGERPRINT" ] || refuse "the key at $BASE/KEY.gpg is ${have:-not a key}, not Dettivo's release key $FINGERPRINT. Nothing was changed."
say "The key is Dettivo's release key ($FINGERPRINT)."

# The commands, as root runs them; sudo prefixes them for everyone else.
sudo_=""
if [ "$(id -u)" != 0 ]; then
    sudo_="sudo "
fi
key="$work/KEY.gpg"
commands="${sudo_}pacman-key --add $key
${sudo_}pacman-key --lsign-key $FINGERPRINT"
block="[dettivo]
SigLevel = Required DatabaseRequired
Server = $BASE/arch/\$arch"
configured=0
if [ -r "$PACMAN_CONF" ] && grep -q '^\[dettivo\]' "$PACMAN_CONF"; then
    configured=1
else
    commands="$commands
printf '\\n[dettivo]\\nSigLevel = Required DatabaseRequired\\nServer = $BASE/arch/\$arch\\n' | ${sudo_}tee -a $PACMAN_CONF >/dev/null"
fi
noconfirm=""
if [ "$yes" = 1 ]; then
    noconfirm=" --noconfirm"
fi
commands="$commands
${sudo_}pacman -Syu --needed${noconfirm} dettivo-bin"

say ""
if [ "$configured" = 1 ]; then
    say "$PACMAN_CONF already lists the [dettivo] repository."
else
    say "This adds the signed [dettivo] repository to $PACMAN_CONF:"
    say ""
    say "$block"
fi
say ""
say "These commands run:"
printf '%s\n' "$commands" | sed 's/^/  /' >&2
say ""

if [ "$dry_run" = 1 ]; then
    say "Dry run: nothing was changed."
    exit 0
fi
[ "$configured" = 1 ] || need pacman "this is not an Arch system"
if [ -n "$sudo_" ]; then
    need sudo "run the commands above as root instead"
fi
# Input for the commands themselves (sudo's password, pacman's prompts):
# the terminal when there is one; a piped script's stdin is the script.
input=/dev/null
# A subshell, because a failed redirection would end a POSIX shell.
if (exec </dev/tty) 2>/dev/null; then
    input=/dev/tty
fi
if [ "$yes" = 0 ]; then
    if [ "$input" = /dev/null ]; then
        say "No terminal to ask on: run the commands above yourself, or run this script again with --yes."
        exit 1
    fi
    printf 'Run them now? [y/N] ' >&2
    read -r answer </dev/tty || answer=""
    case "$answer" in
        y | Y | yes | YES) ;;
        *) say "Nothing was changed."; exit 1 ;;
    esac
fi

printf '%s\n' "$commands" | while IFS= read -r command; do
    say "+ $command"
    sh -c "$command" <"$input" || exit 1
done || refuse "a command failed; the ones above it ran."

say ""
say "Dettivo is installed and pacman -Syu keeps it updated. In your session, once:"
say "  systemctl --user enable --now dettivod.socket"
say "  dettivo setup omarchy      # on Omarchy; dettivo setup hyprland on plain Hyprland"
