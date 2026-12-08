#!/usr/bin/env bash
# Build the signed pacman repository for one release (ADR 0113): the
# release's dettivo-bin package with a detached signature, and the
# `dettivo` database that lists it, signed too, laid out as
# https://pkg.dettivo.dev/arch/x86_64/ serves it. The database lists only
# this release, so the tree is rebuilt from the package alone every time.
# The names pacman fetches (dettivo.db, dettivo.files and their .sig) are
# real files rather than repo-add's symlinks, because the bucket has no
# symlinks.
#
# Usage: scripts/packaging/repo-arch.sh <dettivo-bin-*-x86_64.pkg.tar.zst> <out-dir>
# GNUPGHOME is the home scripts/packaging/signing-key.sh prepared, and
# the signing key is the one it recorded there. Prints the repository
# directory.
set -euo pipefail

package="${1:?usage: repo-arch.sh <package> <out-dir>}"
out="${2:?usage: repo-arch.sh <package> <out-dir>}"
fail() { echo "repo-arch: $1" >&2; exit 1; }
[ -n "${GNUPGHOME:-}" ] || fail "GNUPGHOME is not set; run scripts/packaging/signing-key.sh first"
# The exact signing key signing-key.sh chose, never one gpg picks.
[ -s "$GNUPGHOME/signing-key" ] || fail "$GNUPGHOME/signing-key is missing; run scripts/packaging/signing-key.sh first"
key="$(head -n 1 "$GNUPGHOME/signing-key")"
command -v repo-add >/dev/null || fail "repo-add is not installed (pacman -S pacman)"
name="$(basename "$package")"
case "$name" in
  dettivo-bin-*-x86_64.pkg.tar.zst) ;;
  *) fail "$name is not a dettivo-bin x86_64 package" ;;
esac
case "$name" in *-debug-*) fail "$name is a debug package" ;; esac
[ -f "$package" ] || fail "$package is missing"

dir="$out/arch/x86_64"
[ ! -e "$dir" ] || [ -z "$(ls -A "$dir")" ] || fail "$dir is not empty"
mkdir -p "$dir"
cp "$package" "$dir/$name"
gpg --quiet --detach-sign --no-armor --local-user "$key" --output "$dir/$name.sig" "$dir/$name"
# repo-add signs the database with the same key and embeds the package
# signature in it (--include-sigs), so a pacman that does not fetch .sig
# files still checks the package against the database.
repo-add --quiet --sign --include-sigs --key "$key" "$dir/dettivo.db.tar.zst" "$dir/$name" >/dev/null
for link in dettivo.db dettivo.db.sig dettivo.files dettivo.files.sig; do
  if [ -L "$dir/$link" ]; then
    target="$(readlink -f "$dir/$link")"
    rm "$dir/$link"
    cp "$target" "$dir/$link"
  fi
done
for file in "$name" dettivo.db dettivo.db.tar.zst dettivo.files dettivo.files.tar.zst; do
  [ -f "$dir/$file" ] && [ -f "$dir/$file.sig" ] || fail "$file or its signature is missing"
  gpg --quiet --verify "$dir/$file.sig" "$dir/$file" 2>/dev/null || fail "$file.sig does not verify"
done
desc="$(tar -xOf "$dir/dettivo.db" --wildcards '*/desc')" || fail "could not read desc from $dir/dettivo.db"
grep -qx '%PGPSIG%' <<<"$desc" || fail "the database does not carry the package signature"
echo "$dir"
