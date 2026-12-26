#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

node --test scripts/release/release-scripts.test.mjs
VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
if [[ -z "$VERSION" ]]; then
  echo "could not read [workspace.package].version from Cargo.toml" >&2
  exit 1
fi
node scripts/release/validate-release.mjs --tag "v${VERSION}" --skip-source-check
