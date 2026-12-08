# Phase 2 — SQLite store and CLI

**Status:** complete and on `main`.

This is the per-phase completion record. The implementation originally landed
through the consolidated phase stack (#9); the per-phase PR was closed during
that consolidation. This record preserves the phase-specific PR and evidence.

## Delivered

- `engine-store-sqlite`: durable aggregate, steps, attempts, waits, signals,
  events, idempotency keys, workload contracts
- Atomic state + event commits in one transaction
- WAL + `synchronous=FULL`; restart-safe
- `execution-engine` CLI: submit, lease, heartbeat, commit, complete, fail, status,
  events, list, signal, cancel, pause, resume, tick, purge

## Verification

```text
cargo test -p engine-store-sqlite       5 passed
cargo test -p engine-cli                1 passed
```

Covered: restart recovery, event persistence, idempotency across restart,
purge, and CLI round trip.
