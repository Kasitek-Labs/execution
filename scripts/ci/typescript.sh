#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

cargo build -p kasitek-execution-server
pnpm --dir sdk/typescript install --frozen-lockfile
pnpm --dir sdk/typescript build
pnpm --dir sdk/typescript test
