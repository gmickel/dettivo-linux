#!/usr/bin/env bash
# Whether the AUR can take Dettivo's packages yet (ADR 0069, ADR 0113): if
# account registration is open, and whether the package names dettivo and
# dettivo-bin are still free. When both say yes, the ADR 0069 switch-on
# steps apply; making the account stays a person's job.
#
# The register page often answers with a proof-of-work challenge a script
# cannot pass; registration is then reported as unknown and the page is
# named so a person can look. The names come from the AUR RPC (v5 info),
# read with jq; only a "multiinfo" answer counts.
#
# Usage: scripts/packaging/aur-status.sh
# Prints one line each for registration, dettivo and dettivo-bin; exits 0,
# or 2 when the RPC does not answer. DETTIVO_AUR_REGISTER_URL and
# DETTIVO_AUR_INFO_URL point it at other pages (the packaging tests).
set -euo pipefail

register_url="${DETTIVO_AUR_REGISTER_URL:-https://aur.archlinux.org/register}"
info_url="${DETTIVO_AUR_INFO_URL:-https://aur.archlinux.org/rpc/v5/info?arg%5B%5D=dettivo&arg%5B%5D=dettivo-bin}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

page="$work/register.html"
if ! curl -fsSL --max-time 30 -o "$page" "$register_url" 2>/dev/null; then
  # A closed page answers 503, which -f treats as a failure; keep its body.
  curl -sSL --max-time 30 -o "$page" "$register_url" 2>/dev/null || : >>"$page"
fi
if grep -qi 'registration is temporarily closed\|registration is closed' "$page"; then
  echo "registration: closed"
elif grep -q 'name="U"' "$page" && grep -qi 'register' "$page"; then
  echo "registration: open"
else
  echo "registration: unknown (the page did not say; open $register_url in a browser)"
fi

info="$work/info.json"
curl -fsSL --max-time 30 -o "$info" "$info_url" 2>/dev/null || {
  echo "aur-status: the AUR RPC did not answer ($info_url)" >&2
  exit 2
}
command -v jq >/dev/null || { echo "aur-status: jq is not installed (pacman -S jq)" >&2; exit 2; }
# A multiinfo answer whose rows are all packages with a name, as many as
# it counts; anything else is malformed and says nothing about the names.
jq -e '.type == "multiinfo" and (.results | type == "array") and (.resultcount == (.results | length)) and all(.results[]; type == "object" and (.Name | type == "string"))' "$info" >/dev/null 2>&1 || {
  echo "aur-status: the AUR RPC did not answer with package info: $(jq -r '.error // .type // "unreadable"' "$info" 2>/dev/null || echo unreadable)" >&2
  exit 2
}
for name in dettivo dettivo-bin; do
  if jq -e --arg name "$name" 'any(.results[]; .Name == $name)' "$info" >/dev/null; then
    echo "$name: taken"
  else
    echo "$name: free"
  fi
done
