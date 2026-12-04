# Phase 5 — PostgreSQL store and async persistence

**Status:** complete and on `main`.

This is the phase completion record; the implementation originally landed via
the consolidated stack (#9).

## Delivered

- Async `Store` port
- SQLite mutex-backed connection for async handlers
- PostgreSQL store using `sqlx` with JSON aggregate + normalized tables
- `FOR UPDATE SKIP LOCKED` leasing, row-locked updates, atomic state + events
- Advisory-locked migrations; server selects PostgreSQL via `DATABASE_URL`

## Verification

```text
TEST_DATABASE_URL=... cargo test -p engine-store-postgres --test postgres -- --ignored
  5 passed
```

Covered: round trip/events, two-worker race, stale fencing, idempotency, contract
persistence.

