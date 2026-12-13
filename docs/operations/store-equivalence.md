# Store equivalence: SQLite and PostgreSQL

Both stores implement the same engine contract (`Engine<S>` over a shared
store trait). This page records how equivalence is verified and where the
stores intentionally differ operationally.

## Verification

CI runs three relevant jobs/tests on every push and pull request:

- **`test`** — `cargo test --workspace` (SQLite-backed suites included)
- **`postgres`** — `cargo test -p kasitek-execution-store-postgres --test postgres -- --ignored`
  and `cargo test -p kasitek-execution-server --test multi_replica -- --ignored`
  against a `postgres:16` service container (`TEST_DATABASE_URL` env)
- **`typescript`** — SDK contract tests against the compiled server

The PostgreSQL and multi-replica suites are marked `#[ignore]`; a default
`cargo test --workspace` does not run them. They need a live database and are
exercised by the CI `postgres` job.

The Postgres suite mirrors the core SQLite contract scenarios:

| Scenario | SQLite (`restart.rs`) | PostgreSQL (`postgres.rs`) |
|---|---|---|
| Round-trip + events persisted | `events_are_persisted_with_each_transition` | `postgres_round_trip_and_events` |
| Lease race (two workers, one execution) | — | `postgres_two_workers_race_for_one_execution` |
| Fencing stale attempts | `committed_steps_and_fencing_survive_restart` | `postgres_fences_stale_attempts` |
| Idempotency uniqueness | `idempotency_key_survives_restart` | `postgres_idempotency_is_unique` |
| Workload contracts persisted | `workload_contracts_survive_restart` | `postgres_contracts_are_persisted` |
| Purge terminal executions | `purge_removes_terminal_executions_and_events` | — (covered by server/API tests) |

## Intentional divergences

The contract surface is intended to be identical: leases, fencing tokens, step
journaling, event persistence and idempotency semantics. These code-level
differences do not change that surface but matter operationally:

- **Claim scan.** SQLite selects up to 10 ready candidates once
  (`ORDER BY created_at, id LIMIT 10`). PostgreSQL loops one candidate at a
  time with an exclusion list, so it can scan further in one call. With the
  current lease checks a ready candidate should always be leasable, but the
  bound is real.
- **Transactions and writers.** SQLite uses one `Mutex<Connection>` per process
  and `rusqlite`'s deferred transactions. It is not verified for multiple
  processes writing one file. PostgreSQL uses a connection pool, row locks and
  `FOR UPDATE SKIP LOCKED`, and is the tested multi-replica path.
- **Purge count.** SQLite returns `usize`; PostgreSQL returns `u64`. The server
  normalizes the value.
- **Schema.** Both stores create the same tables without foreign keys; cleanup
  is manual in both.

Deployment-shape differences:

- **SQLite** — single file, single-process; the right choice for local dev
  and single-node deployments. Writes serialise through one connection.
- **PostgreSQL** — multi-process/multi-replica capable; required for
  horizontally scaled deployments. Connection pooling and schema creation are
  PostgreSQL-specific.

## Running the Postgres suite locally

```bash
docker run -d --name engine-pg -e POSTGRES_PASSWORD=postgres \
  -e POSTGRES_DB=engine_test -p 5432:5432 postgres:16
TEST_DATABASE_URL=postgres://postgres:postgres@localhost:5432/engine_test \
  cargo test -p kasitek-execution-store-postgres --test postgres -- --ignored
TEST_DATABASE_URL=postgres://postgres:postgres@localhost:5432/engine_test \
  cargo test -p kasitek-execution-server --test multi_replica -- --ignored
```
