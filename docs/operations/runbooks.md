# Runbooks

Operator actions for the alerts in `observability/prometheus-alerts.yaml`.
See also [backup/restore](backup-restore.md),
[security](security.md), and the hard-separated
[deployment blueprint](deployment-blueprint.md).

## RB-001 — Engine down

**Signal:** `EngineDown` alert, or `/health` failing.

1. Check the process/service and its logs (structured JSON on stderr).
2. Check the store: PostgreSQL reachable (`/ready` failing = store down);
   SQLite file present with disk space (`df -h`).
3. Crash-looping after a deploy? Roll back (`helm rollback` or previous
   image) — journal data written by newer schema versions is rejected by
   older binaries (`UNSUPPORTED_SCHEMA_VERSION`), so roll forward after
   fixing rather than downgrading past a schema bump.
4. Restart and confirm `/health` + `/ready`, then watch rates recover in
   Grafana.

A restart does **not** reclaim in-flight work by itself. The server starts no
background ticker, so an attempt whose lease expired while the process was
down stays `running`. Reconcile expired leases explicitly:

```bash
curl -s -X POST http://127.0.0.1:8080/v1/admin/tick \
  -H "authorization: Bearer $ENGINE_AUTH_TOKEN" \
  -H "x-tenant-id: ${ENGINE_TENANT_ID:-default}"

# SQLite deployment: the CLI can advance the same state directly.
kasitek-execution --db /srv/engine.sqlite tick
```

The first tick records `LeaseExpired` and, while attempts remain, moves the
execution to `retry_waiting` with the retry backoff (default 1 s, doubling,
capped at 60 s); with the attempt budget exhausted it moves to `failed`.
Tick again after the delay to move a retry-waiting execution to `ready`; a
worker can then lease it. Until someone ticks, the abandoned execution holds
no worker and makes no progress. Committed steps are not lost.

## RB-002 — Store unreachable / degraded

**Signal:** `/ready` failing while `/health` passes; rising store errors.

1. PostgreSQL: check the database is up, connections not exhausted
   (pool is 16/replica — scale the DB or reduce replicas), and disk space.
2. SQLite: check file permissions and free disk; a full disk surfaces as
   store errors on writes.
3. Do **not** switch stores in place, and do not expect a backup to convert
   store kinds: `scripts/backup.sh` and `scripts/restore.sh` only restore
   SQLite to SQLite or a PostgreSQL dump to PostgreSQL. There is no
   cross-store migration tool. Re-submit work from the source system or
   rebuild the new store before cutting traffic over, then verify with the
   restore drill.

## RB-003 — Lease starvation

**Signal:** `LeaseStarvationSuspected` / `NoStepsCommitted` — executions
submitted but no leases or step commits.

1. Are workers running and polling this deployment? Check worker logs and
   that their `x-tenant-id` / auth matches this engine.
2. Worker signature failures: verify `ENGINE_WORKER_SECRET` matches on
   all workers (signed worker requests fail closed).
3. Check executions aren't paused: inspect a stuck execution in the run
   inspector — `paused=true` executions are never leased; resume via
   `POST /v1/executions/:id/resume`.
4. Check rate limiting: sustained `429`s mean the per-minute cap
   (`ENGINE_RATE_LIMIT_PER_MINUTE`) is below worker polling demand.
5. Check for `running` executions whose attempts have expired: work is
   reclaimed only when someone calls `POST /v1/admin/tick` (see RB-001).
   Run it on a schedule if workers can disappear without failing cleanly.

## RB-004 — Payload decryption failures

**Signal:** reads returning store errors mentioning payload decryption,
or `unknown payload key id`.

1. A key was removed from `ENGINE_TENANT_KEYS` too early (see rotation
   procedure in [security.md](security.md)). Redeploy with the full
   keyring (old + new keys) immediately.
2. Verify the offending envelope's `kid` against the configured ring.
3. Do not "fix" by deleting executions; restore the missing key instead.

## RB-005 — Certificate problems (TLS/mTLS)

**Signal:** clients failing handshakes after a certificate change.

1. Server cert expired/not-yet-valid: check `notAfter` on
   `ENGINE_TLS_CERT`; renew and redeploy.
2. mTLS clients rejected: their cert must chain to
   `ENGINE_TLS_CLIENT_CA` and be currently valid. Rotate by adding the
   new CA to the bundle first, redeploying clients, then removing the old.
3. Wrong-CA or missing client certs fail at handshake (no HTTP error) —
   check client-side TLS errors first, not server logs.

## RB-006 — Store growth / retention

**Signal:** disk pressure on the store volume.

1. Check growth: execution journal is append-only by design.
2. Run the retention sweep (`scripts/retention.sh` for SQLite, or
   `POST /v1/admin/purge` for the server) with a `before` timestamp
   outside your retention window. Purge removes terminal executions
   only — running work is never deleted.
3. For PostgreSQL, use the admin endpoint: the CLI and `retention.sh`
   open a SQLite file and cannot purge a PostgreSQL deployment. For
   SQLite, stop or quiesce the server before running the CLI sweep so the
   file has one writer.
4. Back up before large purges; purged journals are unrecoverable.
