#!/usr/bin/env bash
# Restore drill (SQLite path): seed a database with the CLI, back it up with
# scripts/backup.sh, restore it to a fresh file with scripts/restore.sh, and
# verify the original execution is intact in the restored store.
set -euo pipefail

cd "$(dirname "$0")/.."
BIN="${ENGINE_CLI:-target/debug/kasitek-execution}"
if [[ ! -x "$BIN" ]]; then
  cargo build -p kasitek-execution-cli
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
DB="$TMP/engine.sqlite"

"$BIN" --db "$DB" submit --id drill-1 --workload agent --input '{"question":"hi"}' >/dev/null

ENGINE_DB="$DB" bash scripts/backup.sh "$TMP/backups" >/dev/null
BACKUP_FILE="$(ls -t "$TMP"/backups/engine-*.sqlite | head -n 1)"
echo "drill: backup $BACKUP_FILE"

bash scripts/restore.sh "$BACKUP_FILE" "$TMP/restored.sqlite" >/dev/null

STATUS="$("$BIN" --db "$TMP/restored.sqlite" status drill-1)"
grep -q '"id": "drill-1"' <<<"$STATUS" || {
  echo "drill: restored execution missing" >&2
  exit 1
}
echo "drill: OK (submit -> backup -> restore -> status drill-1)"
