# Concurrency and work distribution

Workers pull work from the store. There is no scheduler, no dispatch
queue and no per-tenant fairness rule. What the server does enforce is a
process-wide HTTP concurrency layer, a body limit and a request rate limit.
This page separates those measured limits from the capacity model that was
planned but never built, and records what each store does when several
workers claim at once.

## How a worker gets work

`Engine::lease` calls `Store::claim_next(worker, now, lease_ms)`. A candidate
must be `Ready` and not paused; `Waiting`, `RetryWaiting` and terminal
executions are skipped. Candidates are ordered by `created_at ASC, id ASC`,
so the store is first-in, first-out by submission time, with the id breaking
ties.

- **SQLite** reads up to 10 ready ids once, then tries each. If a candidate
  races into a non-leasable state (`InvalidTransition` or `Conflict`), it
  moves to the next id. It never re-queries for more rows in the same call.
- **PostgreSQL** selects one candidate at a time with
  `FOR UPDATE SKIP LOCKED`, excludes ids it already tried, and continues until
  it finds a leasable row. Locking one row at a time avoids blocking every
  ready row from concurrent replicas.

There is no priority, deadline, workload affinity, per-worker slot count or
tenant quota in `claim_next`. A worker can hold any number of leases; its own
poll loop decides how many it asks for. `POST /v1/worker/register` negotiates
a protocol version and echoes capabilities, but stores no worker, capacity or
availability record.

When the wait remains pending, `suspend` persists it and moves the execution
to `Waiting`, so `claim_next` will not return it until the wait resolves. A
signal already queued or a deadline already reached resolves immediately and
leaves the execution `Ready`. `RetryWaiting` likewise stays out of the claim
scan until a tick promotes it to `Ready`; retries are not scheduled by the
worker.

The run-session lease (`POST /v1/worker/run-sessions/lease`) is still pull
based. When no work exists it sleeps 250 ms and retries until `wait_ms`
elapses, capped at 30 seconds. It is a long poll, not a notification channel.

## Two workers, one execution

Leasing is a store transaction. Two concurrent `POST /v1/worker/lease`
requests may target the same ready execution, but only one store transaction
wins; the other gets `None`.
`http_two_workers_race_for_one_execution` asserts exactly one lease. The
winner receives the next attempt and fencing token; the loser's poll simply
returns no work.

A second lease for the same running execution returns `None`
(`a_second_lease_returns_none_while_running`). Expiry does not make it
leasable again by itself: it must first be ticked to `RetryWaiting`, then
ticked again after the backoff to `Ready`. See the
[recovery guide](recovery.md#boundary-4-a-stale-worker-reports).

## Limits the server enforces

| Limit | Value | Source | Scope |
|---|---|---|---|
| Concurrent HTTP requests | 64 | `ConcurrencyLimitLayer::new(64)` in `crates/kasitek-execution-server/src/lib.rs` | Whole process, no environment variable |
| Request body | 1 MiB | `DefaultBodyLimit::max(1_048_576)` in the same file | Every route |
| Authorized requests per minute | 600 by default | `ENGINE_RATE_LIMIT_PER_MINUTE`; `0` disables | Whole process, checked per authorized API call |
| Run-session long-poll wait | 30 seconds maximum | `wait_ms.min(30_000)` in `worker_run_session_lease` | Per request, 250 ms polling interval |

The rate limit is a fixed 60-second window counted in one process. It is not
per tenant, per worker or per route, and it is shared by worker and operator
traffic. When the window is full the server returns HTTP 429
`RATE_LIMITED`. Because V1 is single-tenant per deployment, cross-tenant
fairness is a deployment split, not a setting inside this server.

`/health`, `/ready`, `/metrics`, `/v1/protocol`, `/openapi.json` and the
static inspector are not behind the bearer/tenant check, so they do not
consume that window.

What is **not** implemented: admission control with capacity, bounded ready
queues, worker slot advertising, priority classes, backpressure to
submitters, or fair sharing between workloads. The old slot illustration in
[`08-concurrency.svg`](../diagrams/08-concurrency.svg) shows a scheduler that
the code does not implement and is not reproduced here.

## Store concurrency

Both stores commit state and events in one transaction, so a lease or step
commit cannot expose half a transition.

| Concern | SQLite | PostgreSQL |
|---|---|---|
| Serialization | One `Mutex<Connection>` per process; WAL and `synchronous=FULL` | Connection pool, maximum 16 |
| Claim lock | Single writer behind the mutex | `SELECT ... FOR UPDATE SKIP LOCKED`, one row at a time |
| Update lock | Single writer | `SELECT ... FOR UPDATE` on the execution row |
| Writer scope | One process; sharing the file between processes is not tested or supported | Multiple replicas by design |
| Claim scan | Up to 10 candidates per call | Continues until a row leases or none remain |

SQLite transactions are started with `Connection::transaction()`, which is a
deferred transaction, not `BEGIN IMMEDIATE` as ADR 0004 describes. The
`Mutex<Connection>` serializes callers in one process, so this is a
documentation/code mismatch and a cross-process locking risk rather than a
problem for the tested shape. The store uses a 5-second busy timeout.

PostgreSQL's `SKIP LOCKED` claim is implemented in code and covered by tests
that are `#[ignore]` without `TEST_DATABASE_URL`. Those tests and the CI job
exist, but neither was executed for this page. Do not read the SQLite results
as evidence for a live cluster; see
[store equivalence](../operations/store-equivalence.md) for the test matrix.

## Fencing under concurrency

Every lease increments the execution's `attempt_number` and
`fencing_token`. A write is accepted only from the current attempt of a
`Running` execution, with a matching attempt id, token and worker, and an
unexpired stored lease. This makes the following safe:

- two workers cannot both write as the owner of one execution;
- a worker that re-leases after a retry cannot use its old lease;
- a paused or cancelled execution rejects writes from its former attempt.

Two limits belong with the guarantee:

- Fencing is per execution, not per step or logical operation. Steps are
  journal keys; the token does not travel to the provider.
- Fencing does not prevent an external effect made by a stale worker, and it
  cannot roll one back. Deduplicate at the provider or reconcile explicitly;
  see [effect reconciliation](../operations/security.md#effect-reconciliation).

The token is a saturating `u64`. At exhaustion it stops increasing rather than
failing, so the attempt id remains the distinguishing field even though the
token is no longer unique and increasing.

## Operating with these limits

- Workers poll; start more pollers when lease latency grows. There is no
  server-side worker registry to inspect.
- One worker can lease all ready work before other workers poll; nothing in
  the store caps leases per worker or shares work fairly.
- Sustained 429s mean the process rate limit is below total poll and operator
  demand. Raise `ENGINE_RATE_LIMIT_PER_MINUTE` or reduce polling frequency.
- A crashed worker's execution stays `Running` after expiry until a tick.
  Without an external tick loop, an operator must call `POST /v1/admin/tick`
  or `kasitek-execution tick`. The [runbooks](../operations/runbooks.md) cover
  recovery actions; the
  [recovery walkthrough](recovery.md#boundary-4-a-stale-worker-reports) covers
  the exact sequence.
- Long-polling does not change FIFO ordering. It reduces empty responses, not
  head-of-line delay.

[Execution concepts](../architecture/concepts.md) ·
[Store equivalence](../operations/store-equivalence.md) ·
[Documentation index](../README.md)
