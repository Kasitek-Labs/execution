#!/usr/bin/env bash
# Retention sweep: purge terminal executions older than RETENTION_DAYS.
# Intended for cron/systemd-timers. Uses the CLI purge command (SQLite
# path); for PostgreSQL run the same purge via the server admin endpoint
# (POST /v1/admin/purge) — see docs/operations/backup-restore.md.
set -euo pipefail

cd "$(dirname "$0")/.."
BIN="${ENGINE_CLI:-target/debug/kasitek-execution}"
if [[ ! -x "$BIN" ]]; then
  cargo build -p kasitek-execution-cli
fi

DAYS="${RETENTION_DAYS:-30}"
BEFORE_MS="$(python3 -c "import time,sys;print(int((time.time()-int(sys.argv[1])*86400)*1000))" "$DAYS")"

"$BIN" --db "${ENGINE_DB:-engine.sqlite}" purge "$BEFORE_MS"
