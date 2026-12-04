#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p engine-server

if [[ -n "${TEST_DATABASE_URL:-}" ]]; then
  cargo test -p engine-store-postgres --test postgres -- --ignored
fi

if [[ -d sdk/typescript/node_modules ]]; then
  (cd sdk/typescript && pnpm build && pnpm test)
fi
