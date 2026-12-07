#!/usr/bin/env bash
# aur-status.sh reads the AUR's answers right, from fixture pages and no
# network: a closed register page, an open one with its form, and a
# proof-of-work challenge (unknown); names free, one taken; and an RPC that
# does not answer.
#
# Usage: scripts/packaging/test-aur-status.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
status="$root/scripts/packaging/aur-status.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail() { echo "test-aur-status: $1" >&2; exit 1; }

printf '<p>New account registration is temporarily closed.</p>\n' >>"$work/closed.html"
printf '<form><input name="U"><button>Register</button></form>\n' >>"$work/open.html"
printf '<html><script>anubis challenge</script></html>\n' >>"$work/challenge.html"
printf '{"resultcount":0,"results":[],"type":"multiinfo","version":5}\n' >>"$work/free.json"
printf '{"resultcount":1,"results":[{"Name":"dettivo-bin","Version":"0.5.1-1"}],"type":"multiinfo","version":5}\n' >>"$work/taken.json"

check() { # check <page> <info>
  DETTIVO_AUR_REGISTER_URL="file://$work/$1" DETTIVO_AUR_INFO_URL="file://$work/$2" "$status"
}
[ "$(check closed.html free.json)" = $'registration: closed\ndettivo: free\ndettivo-bin: free' ] ||
  fail "a closed page and no results must read closed and free"
[ "$(check open.html taken.json)" = $'registration: open\ndettivo: free\ndettivo-bin: taken' ] ||
  fail "the register form and a dettivo-bin result must read open and taken"
out="$(check challenge.html free.json)"
[ "${out%%$'\n'*}" = "registration: unknown (the page did not say; open file://$work/challenge.html in a browser)" ] ||
  fail "a challenge page must read unknown: $out"
check closed.html missing.json >/dev/null 2>&1 && fail "an RPC that does not answer must exit non-zero"

echo "test-aur-status: ok"
