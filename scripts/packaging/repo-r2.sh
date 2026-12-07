#!/usr/bin/env bash
# Shared R2 upload and OpenPGP verification helpers sourced by
# repo-deb-upload.sh and repo-rpm-upload.sh (ADR 0113). Mirrors the safety
# guarantees of scripts/packaging/repo-upload.sh:
# - AWS CLI >= 2.23 CRC32 checksum headers disabled for Cloudflare R2;
# - live <base>/KEY.gpg checked to hold exactly one key, the release key;
# - GPG signatures accepted only when GOODSIG, neither expired nor revoked,
#   and VALIDSIG names the release key as its primary;
# - live metadata reads distinguish 404 / missing file:// from network errors.
# shellcheck disable=SC2034

# Every aws call goes through here. aws CLI 2.23 and newer add CRC32
# checksum headers to each request by default, which R2 rejects; R2 asks
# clients to send and check them only when an operation requires them.
r2_s3() {
  AWS_ACCESS_KEY_ID="$R2_ACCESS_KEY_ID" \
    AWS_SECRET_ACCESS_KEY="$R2_SECRET_ACCESS_KEY" \
    AWS_DEFAULT_REGION=auto \
    AWS_REQUEST_CHECKSUM_CALCULATION=when_required \
    AWS_RESPONSE_CHECKSUM_VALIDATION=when_required \
    aws "$@"
}

# r2_require_creds <dry_run>
r2_require_creds() {
  local dry="$1"
  if [ "$dry" = 0 ]; then
    local var
    for var in R2_ENDPOINT R2_ACCESS_KEY_ID R2_SECRET_ACCESS_KEY; do
      [ -n "${!var:-}" ] || fail "$var is not set; see docs/RELEASING.md"
    done
    command -v aws >/dev/null || fail "the aws CLI is not installed"
  fi
}

# r2_verify_published_key <base> <expected_fpr> <work_dir>
# Downloads <base>/KEY.gpg into <work_dir>/KEY.gpg, verifies it holds exactly
# one key matching <expected_fpr>, and imports it into $GNUPGHOME.
r2_verify_published_key() {
  local base="$1" expected="$2" work="$3" listing keys published
  curl -fsSL --retry 3 -o "$work/KEY.gpg" "$base/KEY.gpg" || fail "$base/KEY.gpg did not download"
  listing="$(gpg --with-colons --show-keys "$work/KEY.gpg" 2>/dev/null || true)"
  keys="$(printf '%s\n' "$listing" | grep -c '^pub:' || true)"
  published="$(printf '%s\n' "$listing" | awk -F: '$1 == "fpr" { print $10; exit }')"
  [ "$keys" = 1 ] || fail "$base/KEY.gpg holds $keys keys, not just the release key"
  [ "$published" = "$expected" ] || fail "$base/KEY.gpg is ${published:-not a key}, not the release key $expected"
  gpg --quiet --import "$work/KEY.gpg" 2>/dev/null
}

# r2_signed_by_release <expected_fpr> <signature_or_clearsigned> [data_file]
# Succeeds only when gpg reports GOODSIG, no expiry/revocation flags, and
# VALIDSIG names <expected_fpr> as its primary key fingerprint.
r2_signed_by_release() {
  local expected="$1" sig="$2" data="${3:-}" status
  if [ -n "$data" ]; then
    status="$(gpg --status-fd 1 --verify "$sig" "$data" 2>/dev/null)" || return 1
  else
    status="$(gpg --status-fd 1 --verify "$sig" 2>/dev/null)" || return 1
  fi
  grep -q '^\[GNUPG:\] GOODSIG ' <<<"$status" || return 1
  if grep -qE '^\[GNUPG:\] (BADSIG|ERRSIG|EXPSIG|EXPKEYSIG|REVKEYSIG|KEYEXPIRED|KEYREVOKED|SIGEXPIRED)( |$)' <<<"$status"; then
    return 1
  fi
  [ "$(awk '$2 == "VALIDSIG" { print $12; exit }' <<<"$status")" = "$expected" ]
}

# r2_fetch_live <base> <key> <dest>: 0 saved, 1 absent (404 / file:// missing),
# exits with error on any other failure so nothing is modified blindly.
r2_fetch_live() {
  local base="$1" key="$2" dest="$3" code
  mkdir -p "$(dirname "$dest")"
  if curl -fsSL -H 'Cache-Control: no-cache' -o "$dest" "$base/$key" 2>/dev/null; then
    return 0
  fi
  rm -f "$dest"
  code="$(curl -sS -o /dev/null -w '%{http_code}' "$base/$key" 2>/dev/null || true)"
  case "$base:$code" in
    *:404 | file://*) return 1 ;;
    *) fail "$base/$key could not be read (HTTP ${code:-none}); nothing was changed" ;;
  esac
}

# r2_put <dry_run> <bucket> <local_file> <key> <cache_control> [content_type]
r2_put() {
  local dry="$1" bucket="$2" file="$3" key="$4" cc="$5" ctype="${6:-application/octet-stream}"
  echo "upload $key ($cc)"
  [ "$dry" = 1 ] && return 0
  r2_s3 s3 cp --quiet --endpoint-url "$R2_ENDPOINT" --cache-control "$cc" --content-type "$ctype" "$file" "s3://$bucket/$key"
}

# r2_rm <bucket> <key>
r2_rm() {
  local bucket="$1" key="$2"
  r2_s3 s3 rm --quiet --endpoint-url "$R2_ENDPOINT" "s3://$bucket/$key"
}
