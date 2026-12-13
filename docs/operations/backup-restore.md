# Backup, restore, and retention

## SQLite

SQLite is the embedded/self-hosted mode. The database is the durable record.

```bash
# Stop admissions and the server, then back up the database.
sqlite3 engine.sqlite ".backup 'engine-$(date +%Y%m%d).sqlite'"
```

Copy the backup off the host. To restore, stop the server, replace
`engine.sqlite`, and restart. Delete stale `-wal`/`-shm` files only after the
database has been closed cleanly.

`scripts/backup.sh` uses `sqlite3 .backup` when `sqlite3` is installed. Without
it, the script copies the file and any sidecars directly, which is safe only
when the server is stopped. The scripted restore verifies the SHA-256 recorded
by the backup when the sibling `checksums.sha256` names the file.

## PostgreSQL

PostgreSQL is the production server store. Use the operator's normal backup
tooling:

```bash
pg_dump --format=custom --file=engine.dump "$DATABASE_URL"
pg_restore --clean --if-exists --dbname="$DATABASE_URL" engine.dump
```

For point-in-time recovery, use the cluster's WAL archive and restore to a
separate database first. Both stores create missing tables on connect
(`CREATE TABLE IF NOT EXISTS`); there is no `ALTER`-based table migration in
this release. Restore a dump from the same release, or compare the restored
schema with a fresh database before admitting work. Execution state carries
`schema_version` and is normalized on read.

Tables: `executions`, `steps`, `attempts`, `waits`, `signals`, `events`,
`idempotency_keys`, `workload_contracts`.

## Retention and purge

Terminal executions can be purged by timestamp (Unix milliseconds):

```bash
curl -X POST http://127.0.0.1:8080/v1/admin/purge \
  -H "authorization: Bearer $ENGINE_AUTH_TOKEN" \
  -H "x-tenant-id: ${ENGINE_TENANT_ID:-default}" \
  -H 'content-type: application/json' \
  --data '{"before": 1735689600000}'   # 2025-01-01T00:00:00Z
```

`before` is a Unix-millisecond timestamp; replace it with the cutoff you mean.
This removes the execution, journal, attempts, waits, signals, events, and its
idempotency keys. Run it from a scheduled job after the retention window.

For a local SQLite store, the equivalent CLI sweep is scripted:

```bash
ENGINE_DB=engine.sqlite RETENTION_DAYS=30 bash scripts/retention.sh
# e.g. nightly cron: 0 3 * * *  cd /opt/execution && ENGINE_DB=/srv/engine.sqlite RETENTION_DAYS=30 scripts/retention.sh
```

The script opens the SQLite file with the CLI, so it cannot purge a PostgreSQL
deployment; use `POST /v1/admin/purge` there. Quiesce the server before a SQLite
sweep so the file has one writer.

## Scripted backup / restore / drill

```bash
# SQLite (ENGINE_DB) or PostgreSQL (DATABASE_URL), timestamped + SHA-256 checksummed
ENGINE_DB=engine.sqlite bash scripts/backup.sh ./backups
DATABASE_URL=postgres://... bash scripts/backup.sh ./backups

# Restore (stop the server first; checksum verified when present)
bash scripts/restore.sh backups/engine-<stamp>.sqlite /srv/engine.sqlite
DATABASE_URL=postgres://... bash scripts/restore.sh backups/engine-<stamp>.dump

# Restore drill: seed -> backup -> restore -> verify original execution intact
bash scripts/drill.sh   # also runs in CI (test job)
```

## Restore verification

1. Start the engine against the restored database.
2. `GET /health` and `GET /ready`.
3. Submit a small execution and complete it through a worker.
4. Query the old execution IDs you expect to retain.
5. Confirm `/metrics` is increasing and no migration errors appear.
