#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

TOKEN="${CARGO_REGISTRY_TOKEN:-}"
if [[ -z "$TOKEN" ]]; then
  echo "CARGO_REGISTRY_TOKEN is required to publish kasitek-execution-contracts and kasitek-execution-client. Configure the repository secret CARGO_REGISTRY_TOKEN and rerun the publish-crates job; refusing to skip required crate publication." >&2
  exit 1
fi

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
API_BASE="${CRATES_IO_API_BASE:-https://crates.io/api/v1/crates}"
CHECK_TIMEOUT="${CRATES_IO_CHECK_TIMEOUT_SECONDS:-30}"
PUBLISH_DELAY="${CRATE_PUBLISH_DELAY_SECONDS:-25}"
PUBLISHED=0

crate_state() {
  local crate="$1"
  local body status
  body="$(mktemp)"
  if ! status="$(curl -sS --max-time "$CHECK_TIMEOUT" -o "$body" -w '%{http_code}' \
    -H "User-Agent: kasitek-release" \
    "${API_BASE}/${crate}/${VERSION}")"; then
    rm -f "$body"
    echo "crates.io lookup failed for ${crate}@${VERSION} (network or TLS error); refusing to publish blindly." >&2
    return 2
  fi
  case "$status" in
    200)
      rm -f "$body"
      return 0
      ;;
    404)
      rm -f "$body"
      return 1
      ;;
    *)
      echo "crates.io lookup for ${crate}@${VERSION} returned HTTP ${status}: $(head -c 300 "$body"); refusing to publish blindly." >&2
      rm -f "$body"
      return 2
      ;;
  esac
}

publish_crate() {
  local crate="$1"
  local exists_status
  set +e
  crate_state "$crate"
  exists_status=$?
  set -e
  if [[ "$exists_status" -eq 0 ]]; then
    echo "${crate}@${VERSION} is confirmed already published on crates.io; skipping publication."
    return 0
  fi
  if [[ "$exists_status" -eq 2 ]]; then
    exit 1
  fi
  echo "${crate}@${VERSION} is confirmed missing from crates.io; running cargo publish checks and publishing."
  cargo publish --dry-run --locked -p "$crate"
  cargo publish --locked -p "$crate"
  PUBLISHED=1
}

publish_crate kasitek-execution-contracts
if [[ "$PUBLISHED" -eq 1 ]]; then
  sleep "$PUBLISH_DELAY"
fi
PUBLISHED=0
publish_crate kasitek-execution-client
echo "Rust crate publication completed for workspace version ${VERSION}."
