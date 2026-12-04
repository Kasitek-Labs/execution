# ADR 0006: PostgreSQL store and concurrent leasing

> Status: accepted · 4 December 2026

## Context

SQLite is single-writer. Production needs multiple workers and, eventually,
multiple server replicas. The engine's `Store` port was synchronous, which
prevented a real PostgreSQL implementation from using `sqlx` without blocking an
async runtime.

The store must claim work without two workers taking the same execution, fence
stale results, and commit state and events together.

## Decision

- Add a PostgreSQL store using `sqlx` and the async `Store` port.
- Keep the JSON aggregate in `executions.state_json`; keep normalized tables for
  steps, attempts, waits, signals, events, and idempotency keys.
- `claim_next` selects ready work with `FOR UPDATE SKIP LOCKED`, then leases and
  commits in the same transaction.
- `update` locks the execution row with `FOR UPDATE`, applies the pure state
  machine, writes state and events, and commits.
- Migrations take a PostgreSQL advisory lock so concurrent server starts cannot
  race DDL.
- The server binary uses PostgreSQL when `DATABASE_URL` is set, otherwise SQLite.

## Consequences

- Multiple workers can lease from one database without duplicate ownership.
- The server's API mutex currently serializes a single process's engine calls;
  multiple replicas still scale through PostgreSQL. A later change can remove
  the mutex by making the engine stateless per request.
- SQLite remains the zero-infrastructure mode; its `Store` implementation uses a
  `Mutex<Connection>` so it is `Sync` across async handlers.
- Backups and PITR are the database operator's responsibility; the engine only
  needs its schema and rows.

## Verification

- `engine-store-postgres/tests/postgres.rs` runs against `TEST_DATABASE_URL`.
- Covered: round trip, event persistence, two-worker race, stale-attempt
  fencing, and idempotency uniqueness.
- CI starts a PostgreSQL 16 service and runs the ignored tests.
