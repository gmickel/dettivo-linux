#!/usr/bin/env bash
# Import the release signing key into a private GnuPG home for one job and
# refuse any other key (ADR 0113). The master key's fingerprint must be
# Dettivo's, and a signing key must have more than 30 days left before it
# expires, so a release never signs with the wrong key or one about to
# lapse. The armoured secret comes from GPG_PRIVATE_KEY and its passphrase
# from GPG_PASSPHRASE; neither is printed. gpg in that home then signs
# without a prompt, which repo-add's own gpg calls need.
#
# Usage: scripts/packaging/signing-key.sh <gnupg-home>
# Prints the master fingerprint and records the chosen signing key, as
# <fingerprint>!, in <gnupg-home>/signing-key for repo-arch.sh.
# DETTIVO_SIGNING_FINGERPRINT names another expected fingerprint (the
# packaging tests' throwaway key); DETTIVO_SIGNING_MIN_DAYS changes the
# 30-day margin.
set -euo pipefail

home="${1:?usage: signing-key.sh <gnupg-home>}"
expected="${DETTIVO_SIGNING_FINGERPRINT:-1CFE6C2535753A58A33EB4EF082ECD68BFF54DDB}"
min_days="${DETTIVO_SIGNING_MIN_DAYS:-30}"
fail() { echo "signing-key: $1" >&2; exit 1; }
[ -n "${GPG_PRIVATE_KEY:-}" ] || fail "GPG_PRIVATE_KEY is not set; see docs/RELEASING.md"
[ -n "${GPG_PASSPHRASE:-}" ] || fail "GPG_PASSPHRASE is not set; see docs/RELEASING.md"

[ ! -e "$home" ] || [ -z "$(ls -A "$home")" ] || fail "$home is not empty; give the job a fresh directory"
umask 077
mkdir -p "$home"
chmod 700 "$home"
export GNUPGHOME="$home"
printf '%s' "$GPG_PASSPHRASE" >>"$home/passphrase"
printf 'batch\npinentry-mode loopback\npassphrase-file %s\n' "$home/passphrase" >>"$home/gpg.conf"
printf 'allow-loopback-pinentry\n' >>"$home/gpg-agent.conf"
printf '%s\n' "$GPG_PRIVATE_KEY" | gpg --quiet --import 2>/dev/null || fail "GPG_PRIVATE_KEY does not import"

# The first fpr record after the first sec record is the master key's.
fingerprint="$(gpg --list-secret-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')"
[ "$fingerprint" = "$expected" ] || fail "the imported key is ${fingerprint:-none}, not the release key $expected"

# The signing key to use, chosen here rather than by gpg: among the sec
# or ssb records with the sign capability, neither expired nor revoked,
# whose secret part is present (field 15 is not #), the one that expires
# last (field 7, empty for never), and only if that is past the margin.
limit=$(($(date +%s) + min_days * 86400))
signing="$(gpg --list-secret-keys --with-colons | awk -F: -v limit="$limit" '
  $1 == "sec" || $1 == "ssb" {
    usable = $12 ~ /s/ && $2 != "e" && $2 != "r" && $15 != "#"
    expires = ($7 == "" ? 4102444800 : $7)
    next_fpr = 1
    next
  }
  $1 == "fpr" && next_fpr {
    next_fpr = 0
    if (usable && expires > best) { best = expires; chosen = $10 }
  }
  END { if (best > limit) print chosen }')"
[ -n "$signing" ] || fail "no signing key of $expected has more than $min_days days left; rotate it (docs/RELEASING.md)"
# The trailing ! makes gpg use exactly this key, never another subkey.
printf '%s!\n' "$signing" >>"$home/signing-key"

# The passphrase works: a throwaway signature, discarded.
printf 'dettivo' | gpg --quiet --detach-sign --local-user "$signing!" >/dev/null 2>&1 ||
  fail "the key does not sign; check GPG_PASSPHRASE"
echo "$fingerprint"
