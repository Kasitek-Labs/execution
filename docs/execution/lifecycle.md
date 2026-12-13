# Execution lifecycle

An execution has one of eight `ExecutionStatus` values and a separate `paused`
flag. An attempt has its own outcome. A failed attempt does not always fail the
execution: with retries left, the execution waits for the next attempt.

A suspended job and a failed attempt with retries left can both return to `Ready`.
The full set of outcomes is in the [transition table](#transitions).

```mermaid
flowchart TD
    accTitle: How a job returns to the ready queue
    accDescr: A lease moves a ready job to running. Suspended jobs return when their wait resolves. Retries return on a tick after backoff.
    Ready("Ready") -->|Lease| Running
    Running -->|Suspend| Waiting
    Running -->|Retry| RetryWaiting
    Waiting -->|Wait resolves| Next("Ready")
    RetryWaiting -->|Tick when due| Next
    classDef default fill:#f6f8fa,stroke:#8494a7,color:#182838
    classDef primary fill:#164da2,stroke:#164da2,color:#fff
    class Running primary
```

## Statuses

| Status | Terminal | Meaning and how it is committed |
|---|---|---|
| `Accepted` | no | The constructor state from `Execution::accept`. `Engine::submit` and `submit_child` call `mark_ready` before the single insert, so production stores commit `Ready` with both events. A stored `Accepted` execution is not produced by a shipped route. |
| `Ready` | no | Eligible for `Store::claim_next`. Reached from a successful submit, a resolved wait, a due retry promotion, an operator retry, or a pause of a running attempt. |
| `Running` | no | Held by a current attempt with a fencing token and lease expiry. Only a matching, unexpired lease may mutate it. |
| `Waiting` | no | Suspended on an approval, timer, signal or child wait. No current attempt; the worker is free. |
| `RetryWaiting` | no | A retry is scheduled at `next_attempt_at` after a retryable failure or lease expiry. Promotion requires a tick. |
| `Completed` | yes | `complete` committed the result under a live lease. |
| `Failed` | yes | A non-retryable failure, or an exhausted retry policy, committed the last error. Only an explicit operator retry leaves this state. |
| `Cancelled` | yes | `cancel` committed a reason. A current wait is dropped; non-terminal children are cancelled too. |

## Transitions

| From | To | Trigger | Code path |
|---|---|---|---|
| `Accepted` | `Ready` | submit or child submit | `Execution::mark_ready` |
| `Accepted` | `Cancelled` | cancel before `mark_ready` | `Execution::cancel` (state-machine edge; no stored `Accepted` comes from a route) |
| `Ready` | `Running` | lease | `Execution::lease` |
| `Ready` | `Cancelled` | cancel | `Execution::cancel` |
| `Running` | `Completed` | complete under a live lease | `Execution::complete` |
| `Running` | `RetryWaiting` | retryable fail with attempts left | `Execution::fail` |
| `Running` | `Failed` | non-retryable fail, or attempts exhausted | `Execution::fail` |
| `Running` | `RetryWaiting` | expired lease with attempts left | `Execution::tick` |
| `Running` | `Failed` | expired lease with attempts exhausted | `Execution::tick` |
| `Running` | `Waiting` | suspend on a wait | `Execution::suspend` |
| `Running` | `Ready` | pause | `Execution::pause`; the attempt ends `Paused` |
| `Running` | `Cancelled` | cancel | `Execution::cancel`; the attempt ends `Cancelled` |
| `Waiting` | `Ready` | resolve the current wait, deliver a matching signal, or fire a due timer on tick | `Execution::resolve_wait`, `signal`, `tick`; commits a step of kind `wait` |
| `Waiting` | `Cancelled` | cancel | `Execution::cancel`; drops the wait without a wait step |
| `RetryWaiting` | `Ready` | tick at or after `next_attempt_at` | `Execution::tick` |
| `RetryWaiting` | `Cancelled` | cancel | `Execution::cancel`; clears `next_attempt_at` |
| `Failed` | `Ready` | operator retry | `Execution::retry`; does not check or consume the retry policy |

`Completed` and `Cancelled` have no outgoing edge. `cancel` on a `Cancelled`
execution returns success without a state change; `cancel` on `Completed` or
`Failed` returns `EngineError::Terminal`. `retry` accepts only `Failed`.

## The paused flag

`paused` is a boolean on the execution and its own store column, not a status.
It is set by `pause` and cleared by `resume` or an operator retry.

| Pause applies to | Effect |
|---|---|
| `Ready` | Sets `paused`; the execution remains `Ready` but `claim_next` skips it. |
| `Running` | Records the attempt as `Paused`, clears `current_attempt`, sets `paused` and moves the execution to `Ready`. |
| `Waiting` | Sets `paused`; the execution stays `Waiting`. Because `tick` returns early while paused, a due timer or approval reminder is deferred until resume. |
| `RetryWaiting` | Sets `paused`; the execution stays `RetryWaiting` and tick cannot promote it until resume. |
| `Completed`, `Failed`, `Cancelled` | Rejected with `EngineError::Terminal`. |

`resume` never changes the status; it only clears the flag. A paused execution
is rejected by `lease` with `EngineError::Conflict("execution is paused")`, and
`tick` returns no events for it. Pause does not drop a wait, cancel a child or
notify a running worker.

## Attempt outcomes

| Outcome | Written when |
|---|---|
| `Completed` | `complete` ends the current attempt |
| `Failed` | `fail` ends the current attempt, whether the execution then retries or fails |
| `Expired` | `tick` finds the lease expiry at or before `now` |
| `Suspended` | `suspend` parks the attempt on a wait |
| `Paused` | `pause` interrupts a current attempt |
| `Cancelled` | `cancel` interrupts a current attempt |

A heartbeat extends the same attempt and writes a `Heartbeat` event; it does
not create an attempt or an outcome. A lease creates the next attempt and
increments both `attempt_number` and `fencing_token`. `end_attempt` clears
`current_attempt`, so at most one attempt is current.

## Races and ordering

Each mutation runs inside one `Store::update` (or `claim_next`) transaction on
one execution. SQLite serializes through its single connection mutex;
PostgreSQL takes the execution row lock. The first committed transaction
decides the outcome; there is no separate ordering rule such as "cancel always
wins".

| Race | If the first commit is… | Result |
|---|---|---|
| `complete` versus `cancel` | `complete` | `Completed`. The cancel then sees a terminal status and returns `409 TERMINAL`. |
| `complete` versus `cancel` | `cancel` | `Cancelled`. The complete then fails the `Running` status check in `ensure_lease` with `409 INVALID_TRANSITION`, not `STALE_ATTEMPT`. |
| late step commit after cancel | — | `409 INVALID_TRANSITION`; the status is no longer `Running`. |
| late step commit after reassignment | — | `409 STALE_ATTEMPT`; the attempt id, token or worker differs. |
| late step commit after expiry, no replacement | — | `409 LEASE_EXPIRED`; the stored expiry is at or before the server clock. |
| duplicate `complete` | — | `409 INVALID_TRANSITION`; completion is not idempotent. |
| duplicate `resolve_wait` | — | `409 INVALID_TRANSITION` after the wait resolved; if the execution is `Waiting` but the id is not current, `409 CONFLICT`. |
| repeated `cancel` | — | State stays `Cancelled`, but another `Cancelled` event is appended. |
| repeated `pause` | — | State is unchanged, but another `Paused` event is appended. |
| worker write versus `tick` | worker write, before expiry | Accepted; the later tick sees an unexpired lease, or a terminal execution, and changes nothing. |
| worker write versus `tick` | worker write, after expiry but before any tick | Rejected with `LEASE_EXPIRED`; the execution stays `Running` until a tick processes the expiry. |
| worker write versus `tick` | `tick` expiry | The execution is `RetryWaiting` or `Failed`, and the worker write is rejected. |

`ensure_lease` checks execution id, then `Running`, then attempt id, token and
worker, then stored expiry. That order is why a write after a terminal
transition reports `INVALID_TRANSITION` rather than a fencing error.

## Invariants

- Submit writes `Ready` and its two events before acknowledging.
- State changes and their events are one store transaction. A duplicate step
  commit writes no event: `AlreadyCommitted` is the exception.
- Only the current, unexpired attempt can change execution state. Fencing
  protects engine state, not an external effect.
- Terminal states are final, apart from the explicit `Failed` → `Ready` operator
  retry.
- A wait resolution writes its step keyed by the suspended `op_id`.
  `commit_wait_step` returns an existing record rather than overwriting it, but
  the route's status and wait-id checks reject a repeated resolve before that
  point.
- A tick is required for lease expiry, retry promotion and timer deadlines;
  nothing advances them in the background.
- A child can be terminal before its parent's budget release or wait resolution
  succeeds, because those are later, separate updates.

[Execution flow](execution-flow.md) ·
[Crash recovery](recovery.md) ·
[Concepts](../architecture/concepts.md) ·
[Protocol journey](sequence.md) ·
[Documentation index](../README.md)
