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

## PostgreSQL

PostgreSQL is the production server store. Use the operator's normal backup
tooling:

```bash
pg_dump --format=custom --file=engine.dump "$DATABASE_URL"
pg_restore --clean --if-exists --dbname="$DATABASE_URL" engine.dump
```

For point-in-time recovery, use the cluster's WAL archive and restore to a
separate database first. The engine creates its schema on connect; restoring an
older schema requires running the current server once before admitting work.

Tables: `executions`, `steps`, `attempts`, `waits`, `signals`, `events`,
`idempotency_keys`, `workload_contracts`.

## Retention and purge

Terminal executions can be purged by timestamp (Unix milliseconds):

```bash
curl -X POST http://127.0.0.1:8080/v1/admin/purge \
  -H 'authorization: Bearer dev-token' \
  -H 'x-tenant-id: default' \
  -H 'content-type: application/json' \
  --data '{"before": 1735689600000}'
```

This removes the execution, journal, attempts, waits, signals, events, and its
idempotency keys. Run it from a scheduled job after the retention window.

## Restore verification

1. Start the engine against the restored database.
2. `GET /health` and `GET /ready`.
3. Submit a small execution and complete it through a worker.
4. Query the old execution IDs you expect to retain.
5. Confirm `/metrics` is increasing and no migration errors appear.
