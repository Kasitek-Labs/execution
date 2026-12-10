#!/usr/bin/env bash
# Back up the engine store (SQLite file or PostgreSQL) with checksums.
#
# Usage:
#   ENGINE_DB=engine.sqlite bash scripts/backup.sh [output-dir]
#   DATABASE_URL=postgres://... bash scripts/backup.sh [output-dir]
set -euo pipefail

OUT_DIR="${1:-./backups}"
mkdir -p "$OUT_DIR"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"

checksum() {
  python3 - "$1" <<'PY'
import hashlib, pathlib, sys
p = pathlib.Path(sys.argv[1])
print(hashlib.sha256(p.read_bytes()).hexdigest(), p.name)
PY
}

if [[ -n "${DATABASE_URL:-}" && "$DATABASE_URL" == postgres* ]]; then
  DEST="$OUT_DIR/engine-$STAMP.dump"
  pg_dump --format=custom --file="$DEST" "$DATABASE_URL"
else
  SRC="${ENGINE_DB:-engine.sqlite}"
  DEST="$OUT_DIR/engine-$STAMP.sqlite"
  if command -v sqlite3 >/dev/null 2>&1; then
    sqlite3 "$SRC" ".backup '$DEST'"
  else
    # Fallback: file copy (safe when the engine/CLI is not running; the CLI
    # checkpoints on exit). Sidecars are copied alongside when present.
    cp "$SRC" "$DEST"
    for suffix in -wal -shm; do
      [[ -f "$SRC$suffix" ]] && cp "$SRC$suffix" "$DEST$suffix"
    done
  fi
fi

checksum "$DEST" > "$OUT_DIR/checksums.sha256"
echo "backup: $DEST"
