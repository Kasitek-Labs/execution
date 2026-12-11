#!/usr/bin/env bash
# Restore an engine backup created by scripts/backup.sh.
#
# Usage:
#   bash scripts/restore.sh <backup-file> <sqlite-target-path>
#   DATABASE_URL=postgres://... bash scripts/restore.sh <backup.dump>
#
# Stop the engine server before restoring. The file's SHA-256 is verified
# when a sibling checksums.sha256 contains an entry for it.
set -euo pipefail

BACKUP_FILE="${1:?usage: restore.sh <backup-file> [sqlite-target]}"

verify_checksum() {
  local dir sum_file expected actual
  dir="$(dirname "$BACKUP_FILE")"
  sum_file="$dir/checksums.sha256"
  [[ -f "$sum_file" ]] || return 0
  expected="$(awk -v f="$(basename "$BACKUP_FILE")" '$2 == f {print $1}' "$sum_file" | head -n 1)"
  [[ -n "$expected" ]] || return 0
  actual="$(python3 -c "import hashlib,pathlib,sys;print(hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest())" "$BACKUP_FILE")"
  if [[ "$actual" != "$expected" ]]; then
    echo "restore: checksum mismatch for $BACKUP_FILE" >&2
    exit 1
  fi
  echo "restore: checksum OK"
}

verify_checksum

if [[ -n "${DATABASE_URL:-}" && "$DATABASE_URL" == postgres* ]]; then
  pg_restore --clean --if-exists --dbname="$DATABASE_URL" "$BACKUP_FILE"
  echo "restore: postgres restored from $BACKUP_FILE"
else
  TARGET="${2:?usage: restore.sh <backup-file> <sqlite-target>}"
  mkdir -p "$(dirname "$TARGET")"
  if command -v sqlite3 >/dev/null 2>&1; then
    rm -f "$TARGET" "$TARGET-wal" "$TARGET-shm"
    sqlite3 "$BACKUP_FILE" ".backup '$TARGET'"
  else
    cp "$BACKUP_FILE" "$TARGET"
    for suffix in -wal -shm; do
      if [[ -f "$BACKUP_FILE$suffix" ]]; then
        cp "$BACKUP_FILE$suffix" "$TARGET$suffix"
      else
        rm -f "$TARGET$suffix"
      fi
    done
  fi
  echo "restore: sqlite restored to $TARGET"
fi
