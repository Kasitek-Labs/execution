# Component architecture

The workspace is one Rust workspace plus one TypeScript package. The table maps
each package to its responsibility. Modules inside a crate are ordinary Rust
modules, not separately deployed services: nothing in this system is a
"scheduler", "gateway" or "capacity service" process.

| Package | Path | Published | Responsibility |
|---|---|---|---|
| `kasitek-execution-contracts` | `crates/kasitek-execution-contracts` | crates.io | Domain and wire types: `Execution`, `ExecutionStatus`, `Attempt`, `Lease`, `StepRecord`, `Wait`, `Budget`, `ExecutionEvent`, `EngineError`, plus `ProtocolInfo` and protocol negotiation. No I/O, no storage. |
| `kasitek-execution-core` | `crates/kasitek-execution-core` | internal (`publish = false`) | `Engine<S: Store>` command and query facade, the `Store` port, the `Clock` trait, and the in-memory store used by tests and simulation. Owns all lifecycle rules: submit, lease, heartbeat, step commit, complete, fail, suspend, waits, signals, cancel, pause/resume, retry, purge and tick. |
| `kasitek-execution-store-sqlite` | `crates/kasitek-execution-store-sqlite` | internal | `SqliteStore`: schema and migration, one transaction per `insert`/`update`/`claim_next`, JSON execution aggregate plus `steps`, `attempts`, `waits`, `signals`, `events`, `idempotency_keys` and `workload_contracts` tables. One `Mutex<Connection>` per process. |
| `kasitek-execution-store-postgres` | `crates/kasitek-execution-store-postgres` | internal | `PgStore`: the same schema and `Store` behavior over `sqlx`, with row locks, `FOR UPDATE SKIP LOCKED` leasing and a connection pool (16 max). |
| `kasitek-execution-server` | `crates/kasitek-execution-server` | internal | Axum router, bearer and tenant checks, worker HMAC verification, request limits, payload redaction and optional encryption, SSE event replay, admin tick/purge, `/metrics`, static run inspector and optional TLS/mTLS. `ServerStore` delegates persistence to SQLite or PostgreSQL. Binary: `kasitek-execution-server`. |
| `kasitek-execution-client` | `crates/kasitek-execution-client` | crates.io | Rust HTTP client for applications and workers: submit, query, lease, heartbeat, step commit, complete/fail/suspend, waits, events and admin calls. Signs worker requests when a worker secret is set. No store access. |
| `kasitek-execution-cli` | `crates/kasitek-execution-cli` | internal | Operator CLI against a SQLite file, including `tick`, `purge`, `pause`, `resume` and `events`. Binary: `kasitek-execution`. |
| `@kasitek/execution-client` | `sdk/typescript` | npm | TypeScript HTTP client and `DurableExecutionAdapter`. The adapter implements the runtime `ExecutionAdapter` shape from the types it declares and makes a run's steps durable. It declares no dependency on `@kasitek/runtime`; that package is the host's choice. |

## Request path

`kasitek-execution-server` handlers do authentication, decoding, payload
protection and response mapping, then call one `Engine` method. The engine
applies the lifecycle rule inside `Store::update` or `Store::claim_next`, so a
handler cannot commit a transition of its own. The SQLite and PostgreSQL stores
write the changed execution and its events in the same transaction.

## Invariants

- `kasitek-execution-core` depends only on `kasitek-execution-contracts`; the
  transport and database implementations are outside it. A store cannot call
  back into the engine.
- Submission commits `Ready` with the `Accepted` and `Ready` events before it
  acknowledges. Leasing is `Store::claim_next`; there is no push channel.
- Only the current attempt, with a matching attempt id, fencing token, worker
  and unexpired lease, may mutate execution state.
- Terminal states are final. Late results are rejected; a repeated `cancel`
  changes no state but appends another event.
- SQLite is safe for one process; PostgreSQL is the tested multi-replica path.
- The 1 MiB body cap, 64-request concurrency layer and process rate limit apply
  to the whole server process, not to a tenant or a worker.

[System context](context.md) ·
[Data ownership](data-ownership.md) ·
[Execution lifecycle](../execution/lifecycle.md) ·
[Documentation index](../README.md)
