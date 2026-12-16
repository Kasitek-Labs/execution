# Concepts and guarantees

This glossary uses the names the code and HTTP API use. Each entry says what
the engine owns and where the boundary with a worker, provider or host sits.
Crash behaviour and scheduling limits are in the
[recovery guide](../execution/recovery.md) and
[concurrency guide](../execution/concurrency.md).

| Concept | Meaning in this engine |
|---|---|
| **Execution** | The durable record of one submitted workload run: id, pinned workload reference, input, status, journal, waits, usage, budget and tree links. It is the unit of leasing, fencing, retry and cancellation. |
| **Execution status** | `Accepted`, `Ready`, `Running`, `Waiting`, `RetryWaiting`, `Completed`, `Failed` or `Cancelled`. The last three are terminal and final. `paused` is a separate flag, not a status. |
| **Workload reference** | `name@version` (`WorkloadRef`), pinned when the execution is submitted. `POST /v1/executions/:id/reassign` can change the version only while the execution is paused. |
| **Workload contract** | The step keys and kinds a workload version declares it can replay (`WorkloadContract`), plus an option for dynamic keys and allowed kinds. It drives `GET /v1/workloads/:name/impact`, a structural comparison against live journals. It is not consulted when a step is committed. See [ADR 0008](../decisions/0008-workload-contracts-and-deploy-impact.md). |
| **Attempt** | One lease grant of an execution to one worker. Its id is `<execution>:a<n>`; it records the worker, fencing token, start and expiry, and ends with an outcome (`Completed`, `Failed`, `Expired`, `Suspended`, `Paused` or `Cancelled`). One execution has many attempts over its life. |
| **Lease** | The worker's time-bounded ownership of an execution: execution id, attempt id, worker id, fencing token and expiry. `heartbeat` extends it from the server's current time, with no grace window. A lease is per execution, never per step or "logical operation". |
| **Fencing token** | A per-execution counter, incremented on every lease and carried by the attempt, lease and step record. Every mutating worker call checks execution, status, attempt id, token, worker and the stored expiry. An expired current attempt is `LeaseExpired`; a superseded one is `StaleAttempt`. It fences engine state only, not external effects. See [ADR 0003](../decisions/0003-worker-protocol-leases-fencing.md). |
| **Step** | One durable result at a step boundary, not per token. A `StepRecord` holds key, kind, input, output, attempt id, fencing token and commit time. |
| **Journal** | The collection of committed steps for an execution. `commit_step` stores the record and its `StepCommitted` event in one transaction; a repeated key with the same kind returns the stored record and emits no second event. The engine does not replay — clients call `getStep` first. |
| **Step key** | A worker-chosen, deterministic identifier for one step (`StepKey`), for example `t1:model` or an operation id. Replay and deduplication are by this key; the host or runtime chooses it, and the effect-key helper derives from it. |
| **Wait** | A persisted condition that releases the worker and moves the execution to `Waiting`. Kinds: `approval` (request plus optional reminder and escalation deadlines), `timer` (deadline), `signal` (name) and `child` (child execution id). Resolution commits a step of kind `wait`. See [wait handles](#waits-and-resolution). |
| **Pause** | The `paused` flag. `pause` ends any current attempt with outcome `Paused` and makes the execution unleaseable; `resume` clears the flag. A paused `Running` execution returns to `Ready`. Pause is not cancellation. |
| **Budget** | Optional `max_tokens` and `max_cost_micros` for an execution or tree. Workers report usage with `charge` under a lease; exceeding the cap sets `budget_exceeded` and emits `BudgetExceeded`, but does not stop the engine. Child submissions can reserve budget atomically against the parent. |
| **Child execution** | An execution attached to a parent with `parent_id`, `root_id` and `depth`. Depth is capped at 8 and direct children at 16. A parent can wait on a child; completion or failure resolves the wait. Cancellation cascades. |
| **Tick** | One engine pass over stored executions that expires leases, promotes `RetryWaiting` to `Ready` at `next_attempt_at`, fires timer waits, and emits approval reminders and escalations. The server exposes `POST /v1/admin/tick` but starts no background ticker; the CLI exposes `kasitek-execution tick`. |
| **Run session** | The run-oriented HTTP surface: `POST /v1/worker/run-sessions/lease`, `/:id/heartbeat`, `/:id/steps`, `/:id/steps/batch`, `/:id/complete`, `/:id/fail` and `/:id/suspend`. The lease long-polls in 250 ms steps up to 30 seconds. The server tests the lease and batch endpoints; the shipped Rust and TypeScript clients still use the per-step `/v1/worker/lease`, `/steps` and `/complete` routes. See [ADR 0012](../decisions/0012-run-invocation-and-ownership.md). |
| **Idempotency key** | A submit-time key for deduplicating top-level submissions. A replay returns the original only when workload and input match; a different input is `IdempotencyConflict`. A changed retry policy or budget is not compared. Child submission skips this lookup. |
| **Effect idempotency key** | A host-side key of the form `<execution_id>:<step_key>` for a provider call. The engine does not see or enforce it; it exists so a re-executed step presents the same provider key after a crash. |

## Waits and resolution

`resolve_wait` requires the execution to be `Waiting` and the exact current
wait id. A duplicate resolution is `InvalidTransition`, not an idempotent
return. An old wait id cannot resolve a later wait: the engine rejects it with
a conflict and does not commit the later wait step. Signal payloads delivered
with no active wait are queued for a later wait of that name; the queue is
unbounded and has no delivery id, so a caller retry can enqueue a duplicate.
Timer and approval deadlines are evaluated only when the engine ticks.
Cancelling drops a current wait without committing a wait step.

### Producer contract for wait responses (Agents outbox)

The engine stores waits, resolution steps and the journal; it does not own
domain response identity. Producers such as the Agents outbox must apply these
rules (AGT-34):

- **One logical response row.** Persist the response payload and an outbox row
  keyed by `(execution_id, wait_op_id, response_id)` in the same transaction
  before delivering it. Retries reuse that row and payload; the outbox marks it
  delivered only after the engine acknowledges the resolution or reports a
  conflict for a wait whose step already exists with the same output.
- **Duplicates.** Treat a conflict on repeated `resolve_wait` as "already
  delivered" only after reading the committed `wait_op_id` step and confirming
  it matches the response. Never map a conflict into a second wait or a retry
  against a different wait id.
- **Early responses.** If a response is committed before the worker registers
  its wait, the producer either (a) bridges the committed response when
  registering the wait: after `suspend` returns `Waiting`, resolve that exact
  wait with the stored response instead of sending an early signal, or (b) if
  it sends a signal while the execution is still running, sends exactly once
  and verifies the committed wait step payload on resume. Duplicate early
  signals remain queued because the engine has no delivery id.
- **Late responses.** Once the execution is terminal or waiting on a different
  wait id, `resolve_wait` and `signal` fail with a client error. Mark the
  outbox row stale/ignored and surface it; do not retry.
- **Stale wait ids.** Key responses by the current wait id/op id. Never reuse
  a wait id across waits; a stale id is a conflict, not permission to resolve
  the new wait.

Conformance coverage lives in
`sdk/typescript/test/signal-wait-conformance.test.mjs` and exercises the
compiled engine over the TypeScript client: worker replacement, duplicate
resolution rejection, stale wait id rejection, early signal registration and
late response rejection.

## Guarantees and limits

- Submit persists acceptance and ready state with their events before it
  acknowledges. The persistent stores make that one transaction.
- A committed step survives a restart and is readable by the next attempt.
- Only the current attempt can mutate execution state; stale writes are
  rejected.
- Retry backoff is deterministic (no jitter) and capped by the retry policy.
  Defaults: five attempts, 1 second initial delay, multiplier 2, 60 second cap.
- External effects are at-least-once. No engine symbol records a provider
  effect, and fencing cannot undo one. Use
  [effect reconciliation](../operations/security.md#effect-reconciliation).
- `complete`, `fail`, `resolve_wait` and `cancel` are not replay-safe writes;
  only step commits are idempotent by key.
- There is no scheduler, no per-tenant quota and no fairness guarantee. Work
  is pulled FIFO by `created_at, id`; see
  [concurrency](../execution/concurrency.md).

## Engine and host boundary

The engine owns executions, attempts, leases, steps, waits, budgets and
events. The Agent Server owns conversations, messages, session trees and token
streaming; the engine receives opaque step payloads and persists step
boundaries only. A "run session" here is an HTTP lease surface over an
execution, not a conversation object. See
[ADR 0012](../decisions/0012-run-invocation-and-ownership.md).

[Recovery guide](../execution/recovery.md) ·
[Concurrency guide](../execution/concurrency.md) ·
[Security and limits](../operations/security.md) ·
[Documentation index](../README.md)
