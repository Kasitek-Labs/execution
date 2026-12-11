# Store equivalence: SQLite and PostgreSQL

Both stores implement the same engine contract (`Engine<S>` over a shared
store trait). This page records how equivalence is verified and where the
stores intentionally differ operationally.

## Verification

CI runs three relevant jobs/tests on every push and pull request:

- **`test`** — `cargo test --workspace` (SQLite-backed suites included)
- **`postgres`** — `cargo test -p kasitek-execution-store-postgres --test postgres -- --ignored`
  against a `postgres:16` service container (`TEST_DATABASE_URL` env)
- **`typescript`** — SDK contract tests against the compiled server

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

None known at the contract level: leases, fencing tokens, step journaling,
event persistence, and idempotency semantics are intended to be identical.

Operational differences (by deployment shape, not contract):

- **SQLite** — single file, single-process; the right choice for local dev
  and single-node deployments. Writes serialise through one connection.
- **PostgreSQL** — multi-process/multi-replica capable; required for
  horizontally scaled deployments. Connection pooling and migration
  handling are PostgreSQL-specific.

## Running the Postgres suite locally

```bash
docker run -d --name engine-pg -e POSTGRES_PASSWORD=postgres \
  -e POSTGRES_DB=engine_test -p 5432:5432 postgres:16
TEST_DATABASE_URL=postgres://postgres:postgres@localhost:5432/engine_test \
  cargo test -p kasitek-execution-store-postgres --test postgres -- --ignored
```
