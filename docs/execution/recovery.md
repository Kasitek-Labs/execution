# Crash recovery and fencing

A provider can accept an external effect while the worker dies before the
step commit lands. The journal then has no record of the effect, and the next
attempt runs the step again. The engine guarantees durable state around that
window, not the provider call itself. This page walks one operation through
each boundary so you can tell which side — engine, worker or caller — has to
close the gap.

For the per-provider policy (idempotency key, query by reference or
intent-first checkpoint), use
[effect reconciliation](../operations/security.md#effect-reconciliation).
This page does not repeat it.

## Worked operation

Example execution `invoice-run-42`:

- workload `invoice-agent@v1`, pinned at submit;
- step `load-context` reads tenant data (no external effect);
- step `charge-card` calls a payment provider;
- step `send-receipt` sends an email;
- a 30-second lease, as the tests use;
- the default retry policy: five attempts, 1 second initial delay, multiplier
  2, 60-second cap.

`DurableExecutionAdapter.executeStep` calls `getStep` before a step runs and
skips it when a record exists
(`sdk/typescript/src/adapter.ts`). The Rust client exposes `get_step` but
leaves the replay loop to the caller (`crates/kasitek-execution-client`). An
effect-bearing step derives a stable provider key from the execution and step,
for example `invoice-run-42:charge-card` (`effectIdempotencyKey` in
TypeScript, `effect_idempotency_key` in Rust).

The normal path is: submit writes `Accepted` and `Ready` in one store
transaction; worker A leases attempt `invoice-run-42:a1` with fencing token 1;
the worker commits each step; `complete` moves the execution to `Completed`.
Every write below happens under that lease, and every step commit is stored
with its event in the same transaction.

## Boundary 1: crash before the effect

Worker A dies after leasing but before the provider call. No external effect
happened. The journal holds only the steps committed so far, possibly none.

1. The lease expires. Nothing changes until `tick()` runs; see
   [boundary 4](#boundary-4-a-stale-worker-reports).
2. A tick ends attempt 1 as expired, records `LEASE_EXPIRED`, and moves the
   execution to `RetryWaiting` with a 1-second backoff.
3. A later tick promotes it to `Ready`. Worker B leases attempt 2 with fencing
   token 2.
4. The worker calls `getStep` for each earlier key. Committed steps return
   their stored output and are not re-run. `charge-card` has no record, so it
   runs for the first time.

This is the safe case. Re-running pure or read-only steps may repeat work, but
no provider effect is duplicated. Submitting the same workload and input again
with the same `idempotency_key` returns the original execution; it does not
start a second run.

## Boundary 2: the provider succeeded, the commit did not

The payment provider returns success, then the process is killed before
`commitStep` lands. The journal still has no `charge-card` record.

On resume, `getStep("charge-card")` returns `None`, the adapter re-runs the
step, and the host code calls the provider again with the same
`invoice-run-42:charge-card` key. The engine cannot distinguish this from a
first execution: it never sees the provider response, only committed steps.

This is at-least-once for external effects. There is no exactly-once promise.
The outcome depends on the provider:

- **Idempotency key accepted** — the repeat presents the same key and the
  provider returns the original result instead of charging twice.
- **Queryable by reference** — query with the same key before re-executing,
  then commit the provider's result instead of calling again.
- **Neither** — commit an `effect_intent` step before the call and treat an
  intent with no result as an unknown outcome for an operator. Do not retry
  blindly.

The full policy table is in
[effect reconciliation](../operations/security.md#effect-reconciliation).
Fencing cannot help here: a stale worker may already have called the provider
before it lost the lease.

## Boundary 3: the step committed, the response was lost

The `charge-card` commit succeeds, then the worker dies before `complete`.
The journal has the record, including input, output, attempt id and fencing
token.

Worker B leases a new attempt after the lease expires and a tick promotes the
retry (the sequence in
[boundary 4](#boundary-4-a-stale-worker-reports)). It calls
`getStep("charge-card")`; the record is present, so the adapter returns the
stored output without calling the provider. The step is safe across the
restart. A repeat commit of the same key under a current lease returns the
existing record and emits no second `StepCommitted` event. The same key with a
different kind is a conflict.

Terminal calls are different:

- `complete` and `fail` require a live lease; `resolve_wait` requires a
  `Waiting` execution and the exact current wait id. A retry after a committed
  `complete` returns `INVALID_TRANSITION` (HTTP 409), not the original
  success.
- If the response was lost, read the execution (`GET /v1/executions/:id`) and
  the events instead of retrying the write.
- `cancel` is idempotent in state but appends another `Cancelled` event on a
  repeat.

Only step commits are replayable by key. Do not model terminal transitions as
retry-safe.

## Boundary 4: a stale worker reports

Worker A survives but stops renewing (a long pause, a lost heartbeat, a
partition). Its lease expires but the execution is still `Running`.

1. A write from A before any replacement lease is rejected with
   `LEASE_EXPIRED` (HTTP 409). The engine compares the attempt's stored
   expiry with the server clock; there is no grace window.
2. **Nothing reclaims the run automatically.** Lease expiry and retry
   promotion run only inside `Engine::tick`. The server exposes
   `POST /v1/admin/tick` but starts no background ticker. The CLI has
   `kasitek-execution tick`. Until an operator or an external loop ticks, the
   execution stays `Running` with an expired attempt.
3. Tick 1 at or after expiry ends attempt 1 as `Expired`, emits
   `LeaseExpired`, records `LEASE_EXPIRED` and sets `RetryWaiting` with
   `next_attempt_at = now + 1s` under the default policy.
4. Tick 2 at or after `next_attempt_at` promotes the execution to `Ready`.
   With the default 1-second delay, one tick is not enough.
5. Worker B leases. `attempt_number` and `fencing_token` both increase, so
   attempt 2 carries token 2.
6. A late write from A now fails `ensure_lease` on attempt id, token or worker
   and returns `STALE_ATTEMPT` (HTTP 409). If B has already completed, or the
   execution is `RetryWaiting` instead of `Running`, the same write returns
   `INVALID_TRANSITION`.
7. A's provider effect may still have happened. Fencing rejects the stale
   state write; it cannot roll back the effect.

The token is a saturating `u64`; at exhaustion it stops increasing instead of
failing. `ensure_lease` uses the stored attempt expiry, not the `expires_at`
field on the caller's lease.

If the retry budget is exhausted, tick 1 moves the execution to `Failed`
instead of `RetryWaiting`. Operator retry can move a `Failed` execution back
to `Ready`, but it does not consult the retry policy and does not consume an
attempt.

## What each side must do

| Role | Obligation | Why |
|---|---|---|
| Submitter | Send one stable execution id or `idempotency_key` per logical request, and read status after a lost terminal response. | Submit replays only top-level requests with the same workload and input. A concurrent duplicate key can return `IDEMPOTENCY_CONFLICT`. |
| Worker | Use a deterministic step key per unit of work, call `getStep` before every effect, and stop on `LEASE_EXPIRED` or `STALE_ATTEMPT`. | Replay is the client's job; the engine stores and returns steps. A worker that keeps writing after a lost lease only gets rejected. |
| Worker | Renew before expiry and pass a stable effect idempotency key to providers that support one. | Heartbeat extends from the server's current time, with no grace. The SDK heartbeat interval swallows errors, so a lost lease is visible only on the next write. |
| Provider or host | Choose one reconciliation policy per external effect: provider key, query by reference, or intent-first checkpoint. | The effect-applied-before-commit window is outside the engine. |
| Operator | Run `POST /v1/admin/tick` or `kasitek-execution tick` on a schedule when crash recovery or timer waits matter. | Without a tick, expired leases and retry delays never advance. |

No combination of these gives exactly-once external effects. At-least-once is
the contract; deduplication is the provider or host policy.

## What the engine does and does not guarantee

| Property | Status |
|---|---|
| Accepted state, ready state and events are persisted together before acknowledgement | Yes, in the SQLite and PostgreSQL stores |
| A committed step is visible to the next attempt after a restart | Yes; journal commit is atomic with its event |
| A duplicate step key returns the stored record | Yes, for the same kind; input and output are not compared |
| A stale attempt cannot write engine state | Yes; attempt id, fencing token, worker and expiry are checked |
| External effects run exactly once | No; at-least-once, subject to the provider policy |
| An expired lease is reclaimed without a tick | No; the server starts no ticker |
| `complete`, `fail` or `resolve_wait` is idempotent | No; a duplicate is rejected |
| A lost lease produces a worker-side signal | No; the next mutating call fails |

## Tests and verified scope

These cases pass on the current SQLite and in-memory paths:

| Case | Test |
|---|---|
| Expiry becomes a retryable failure with `LEASE_EXPIRED` | `lease_expiry_is_a_retryable_failure` in `crates/kasitek-execution-core/tests/fencing.rs` |
| A reassigned attempt fences the old token | `stale_attempt_cannot_commit_after_reassignment` in `fencing.rs` |
| A duplicate step key returns the committed record | `duplicate_step_commit_returns_the_committed_record` in `fencing.rs` |
| Retry backoff becomes ready only at the deadline | `retryable_failure_backs_off_then_becomes_ready` in `crates/kasitek-execution-core/tests/lifecycle.rs` |
| Steps and fencing survive closing and reopening SQLite | `committed_steps_and_fencing_survive_restart` in `crates/kasitek-execution-store-sqlite/tests/restart.rs` |
| HTTP maps a late commit to 409 and enforces auth | `http_rejects_stale_attempts_and_bad_auth` in `crates/kasitek-execution-server/tests/http.rs` |
| Two concurrent HTTP leases produce exactly one owner | `http_two_workers_race_for_one_execution` in `http.rs` |
| Signal, approval and timer waits release and resume | the five tests in `crates/kasitek-execution-core/tests/waits.rs` |

The targeted run for this page was:

```sh
cargo test --offline --locked -q -p kasitek-execution-core \
  --test fencing --test lifecycle --test waits
cargo test --offline --locked -q -p kasitek-execution-store-sqlite --test restart
```

That is 20 core tests and 5 SQLite restart tests, all passing. The SDK
durability test also replays after a committed step, but it crashes *after*
the commit, not in the provider window.

Not verified here:

- **The provider window.** No test applies a real external effect and crashes
  before its commit; the SDK test covers replay, not uncertain success.
- **Server expiry without an explicit tick.** No test asserts that a run
  stays `Running` after its lease expires and no tick arrives.
- **Heartbeat behaviour.** No test covers renewal before expiry, at expiry, or
  racing a new lease.
- **PostgreSQL and multi-replica modes.** Their tests are `#[ignore]` without
  `TEST_DATABASE_URL`. The SQLite results above do not establish cluster
  behaviour; see [store equivalence](../operations/store-equivalence.md).
- **Multi-process SQLite.** The store serializes through one
  `Mutex<Connection>` per process. Sharing one file between processes is
  neither tested nor supported.

## Diagram

```mermaid
sequenceDiagram
    participant WA as Worker A
    participant P as External Provider
    participant E as Execution Server
    participant WB as Worker B

    WA->>E: POST /v1/worker/lease
    E-->>WA: attempt 1, token 1
    WA->>P: charge-card (key K)
    P-->>WA: 200 OK (effect applied)

    rect rgba(230, 120, 40, 0.15)
        Note over WA,WB: Uncertain window: Worker A dies before commitStep
        Note over WA: crashes before commitStep
        Note over E: no journal record for charge-card
    end

    Note over E: lease expires, then POST /v1/admin/tick x2
    WB->>E: POST /v1/worker/lease
    E-->>WB: attempt 2, token 2
    WA-xE: late write (token 1)
    E-->>WA: 409 STALE_ATTEMPT
    WB->>E: GET steps/charge-card
    E-->>WB: 404 (not committed)
    WB->>P: charge-card (same key K)
    Note over P: deduplicates only if provider honors K
    Note over WA,WB: if A died after commitStep, GET returns the stored output and B skips the provider
```

Worker A sends `charge-card` with effect key `invoice-run-42:charge-card`;
the provider accepts it while the journal stays empty. The lease then expires,
two ticks hand attempt 2 to worker B under a new fencing token, and worker B
either repeats the call or replays a committed step. The sequence composes
boundary 2 and boundary 4: the late write stands for a stale attempt that lost
its lease, not for the dead process itself. The lease is per execution,
attempts are per lease, and the journal is keyed by step, so the numbered
sequence above remains authoritative. Where a repeat cannot be deduplicated,
reconcile against the provider's records or escalate before repeating the
effect.

[Concurrency and work distribution](concurrency.md) ·
[Concepts](../architecture/concepts.md) ·
[Documentation index](../README.md)
