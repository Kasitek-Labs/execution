#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

: "${TEST_DATABASE_URL:?Set TEST_DATABASE_URL to a disposable PostgreSQL database for the PostgreSQL integration tests}"
cargo test -p kasitek-execution-store-postgres --test postgres -- --ignored
cargo test -p kasitek-execution-server --test multi_replica -- --ignored
