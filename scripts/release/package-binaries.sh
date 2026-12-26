#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

TAG="${1:?usage: package-binaries.sh <tag> [binary-dir]}"
BIN_DIR="${2:-target/release}"
ARCHIVE="kasitek-execution-${TAG}-x86_64-unknown-linux-gnu.tar.gz"

for binary in kasitek-execution-server kasitek-execution; do
  if [[ ! -x "$BIN_DIR/$binary" ]]; then
    echo "release binary is missing or not executable: $BIN_DIR/$binary" >&2
    exit 1
  fi
done

rm -rf release-artifacts
mkdir -p release-artifacts
tar -czf "release-artifacts/${ARCHIVE}" -C "$BIN_DIR" kasitek-execution-server kasitek-execution
(cd release-artifacts && sha256sum "${ARCHIVE}" > SHA256SUMS.txt)
echo "Packaged release-artifacts/${ARCHIVE}"
