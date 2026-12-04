# ADR 0004: SQLite store layout and atomic events

> Status: accepted · 4 December 2026

## Context

The SQLite store must persist the full execution aggregate, its step journal,
attempts, waits, signals, idempotency keys, and events. A state change and its
events must commit together, or a projection can show work that never committed
or miss work that did.

SQLite is a single-writer database. The store is used for embedded mode, the
CLI, and tests. PostgreSQL is the production server store in Phase 5.

## Options

1. **Normalize every field into columns.** Clean relational model, but every
   aggregate change requires a wide, error-prone update across many tables.
2. **Store only a JSON aggregate.** Simple and atomic, but impossible to query
   steps, attempts, or events efficiently.
3. **JSON aggregate as source of truth plus normalized derived tables.** The
   aggregate is updated in one row; derived tables support queries and the UI.

## Decision

Use **Option 3**.

- `executions.state_json` is the authoritative aggregate.
- `steps`, `attempts`, `waits`, `signals`, `events`, and `idempotency_keys`
  are derived, queryable tables. Steps and attempts are append-only.
- `insert`, `update`, and `claim_next` run in one `BEGIN IMMEDIATE` transaction.
  The execution row, derived rows, and events commit together.
- Events receive a monotonic per-execution sequence. The event table is
  append-only.
- SQLite runs in WAL mode with `synchronous=FULL` and a busy timeout.
- `purge_terminal_before` removes terminal executions and every derived row,
  including idempotency keys and events.

## Consequences

- Correctness does not depend on a projection or a second write path.
- The JSON aggregate grows with the journal; retention and payload limits matter.
- Pending signals are replaced on each update; their order is deterministic but
  not stable across unrelated updates.
- SQLite remains single-writer. The Postgres store uses row locks and
  `SKIP LOCKED` for concurrent workers.

## Verification

- A restart test commits a step, closes the database, reopens it, and proves the
  step and fencing state survive.
- An event-count test proves accepted, leased, committed, and completed events
  are persisted with their transitions.
- Idempotency keys and purge behavior are tested across restart.
