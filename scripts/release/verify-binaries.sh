#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

ARCHIVE="${1:?usage: verify-binaries.sh <archive>}"
if [[ ! -f "$ARCHIVE" ]]; then
  echo "release archive is missing: $ARCHIVE" >&2
  exit 1
fi

TMP="$(mktemp -d)"
SERVER_PID=""
cleanup() {
  if [[ -n "$SERVER_PID" ]]; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

tar -xzf "$ARCHIVE" -C "$TMP"
if [[ ! -x "$TMP/kasitek-execution-server" || ! -x "$TMP/kasitek-execution" ]]; then
  echo "release archive does not contain executable kasitek-execution-server and kasitek-execution" >&2
  exit 1
fi

HELP_OUTPUT="$("$TMP/kasitek-execution" --help)"
if ! grep -q "Usage: kasitek-execution" <<<"$HELP_OUTPUT"; then
  echo "unpacked CLI help check failed" >&2
  exit 1
fi

PORT="$(python3 - <<'PY'
import socket
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    print(sock.getsockname()[1])
PY
)"
ENGINE_ADDR="127.0.0.1:${PORT}" \
ENGINE_DB="$TMP/engine.sqlite" \
"$TMP/kasitek-execution-server" >"$TMP/server.log" 2>&1 &
SERVER_PID=$!
READY=0
for _ in $(seq 1 50); do
  if curl -fsS "http://127.0.0.1:${PORT}/health" >/dev/null 2>&1; then
    READY=1
    break
  fi
  if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    break
  fi
  sleep 0.2
done
if [[ "$READY" != "1" ]]; then
  echo "unpacked server did not become healthy on 127.0.0.1:${PORT}" >&2
  cat "$TMP/server.log" >&2 || true
  exit 1
fi
echo "Verified unpacked binaries: CLI --help and server /health (${ARCHIVE})"
