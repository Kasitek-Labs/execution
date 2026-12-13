# Execution flow

One execution goes through these requests and no others. The state machine is
the same over the per-step routes and the run-session routes; only the request
shapes differ. To run the per-step path yourself against SQLite, follow
[the worked example](../../examples/README.md).

## 1. Submit

`POST /v1/executions` takes `execution_id`, a `workload` reference
(`name@version`), `input`, and optional `idempotency_key`, `retry_policy` and
`budget`. The engine either returns an existing execution with the same
idempotency key, workload and input, or creates one, moves it to `Ready`, and
writes `Ready` with the `Accepted` and `Ready` events in one store transaction
before it responds. A reused execution id is `409 CONFLICT`. The committed
status after a successful submit is `ready`, not `accepted`.

## 2. Pull a lease

A worker calls `POST /v1/worker/lease` with `worker_id` and `lease_ms`. The
server calls `Engine::lease`, which calls `Store::claim_next`: the first
unpaused `ready` execution ordered by `created_at, id`. The response is a
`Lease` with `execution_id`, `attempt_id`, `fencing_token` and `expires_at`, or
JSON `null` when no work is eligible right then. The lease increments
`attempt_number` and the fencing token, records the attempt and writes the
`Running` state with a `Leased` event.

The run-session route `POST /v1/worker/run-sessions/lease` accepts `wait_ms` and
polls the same lease call every 250 ms, up to 30 seconds, before returning
`null`. It is a long poll, not a subscription or a pushed assignment.

## 3. Execute and commit steps

Before running a step with an external effect, the client calls
`GET /v1/executions/:id/steps/:key`. A returned record is replayed output and
the step must not run again. Otherwise the worker runs the handler and calls
`POST /v1/worker/steps` (or the run-session `/steps` or `/steps/batch`) with the
lease, `key`, `kind`, `input` and `output`.

`Execution::commit_step` checks the lease, stores the record and its
`StepCommitted` event in one transaction. Re-committing the same key with the
same kind returns the stored record and emits no second event; the same key with
a different kind is `409 CONFLICT`. The engine does not execute or replay the
handler; replay is the client checking first.

## 4. Keep the lease alive

`POST /v1/worker/heartbeat` with the lease and `lease_ms` extends
`lease_expires_at` from the server's current time. There is no grace window: a
write at or after `expires_at` fails with `LEASE_EXPIRED` even if no replacement
attempt exists. A worker that stops renewing loses the lease at expiry; its next
write is rejected.

## 5. Wait, or pause

A worker that needs an approval, timer, signal or child result calls
`POST /v1/worker/suspend` (or the run-session `/suspend`) with `op_id` and the
wait kind. The attempt ends as `Suspended`, the execution moves to `Waiting`,
and the worker is free. An already-queued signal or an already-due timer
resolves immediately and commits a step of kind `wait`; otherwise the wait is
persisted.

Resolution comes from `POST /v1/executions/:id/waits/:wait_id/resolve`,
`POST /v1/executions/:id/signals`, a terminal child, or a tick for a timer
deadline. The resolve route requires `Waiting` and the exact current wait id; a
signal matches a wait by name, and a child or timer resolves from committed
state. Resolution commits the wait step and returns the execution to `Ready`. A
duplicate resolve is `409 INVALID_TRANSITION`, or `409 CONFLICT` when the id is
not the current wait.

`POST /v1/executions/:id/pause` sets the separate `paused` flag and ends a
current attempt as `Paused`, moving a `Running` execution to `Ready`.
`POST /v1/executions/:id/resume` clears the flag. A paused execution is not
leasable, and `Engine::tick` skips it, so its timers and retry promotion wait
for resume. Pause is not cancellation.

## 6. Fail, retry and expire

`POST /v1/worker/fail` with an `ExecutionError` ends the attempt. A retryable
error, with attempts left in the policy, moves the execution to `RetryWaiting`
with `next_attempt_at` from the backoff schedule. The default policy is five
attempts, 1 second initial delay, multiplier 2, 60 second cap, no jitter. A
non-retryable error, or an exhausted policy, moves it to `Failed`.

Lease expiry follows the same path, but only inside `Engine::tick`: the attempt
ends as `Expired`, a `LeaseExpired` event is written, and the execution becomes
`RetryWaiting` or `Failed`. A later tick, at or after `next_attempt_at`,
promotes `RetryWaiting` to `Ready`.

**Nothing ticks automatically.** The server exposes `POST /v1/admin/tick` and
the CLI has `kasitek-execution tick`; no background loop calls either. Without a
tick, an expired lease or a due retry stays where it is. See
[recovery](../execution/recovery.md#boundary-4-a-stale-worker-reports).

`POST /v1/executions/:id/retry` is a separate operator action for a `Failed`
execution. It sets `Ready`, clears the failure result and does not consult or
consume the retry policy.

## 7. Complete, fail or cancel

- `POST /v1/worker/complete` with the lease and output commits `Completed` with
  the result. It requires a live lease and `Running`; a second complete is
  `409 INVALID_TRANSITION`. Parent budget release and parent-child wait
  resolution are separate updates after the child's commit.
- A terminal `fail` commits `Failed` with the last error.
- `POST /v1/executions/:id/cancel` with a reason commits `Cancelled`, cascades
  to non-terminal children, drops a current wait without a wait step, and does
  not notify a running worker. The worker learns on its next mutating call.
  Cancelling an already cancelled execution changes no state but appends
  another `Cancelled` event; cancelling a `Completed` or `Failed` execution is
  `409 TERMINAL`.

Which call wins a race is decided by which store transaction commits first, as
detailed in [the lifecycle](lifecycle.md#races-and-ordering).

## 8. Inspect and clean up

`GET /v1/executions/:id` returns committed state; `GET
/v1/executions/:id/steps/:key` returns one journaled step; `GET
/v1/executions/:id/events` replays the event rows once. `DELETE
/v1/executions/:id` removes a terminal execution and its journal. Retention and
backup are in [backup and restore](../operations/backup-restore.md).

## What the caller still owns

- A lost response after `complete`, `fail`, `cancel` or `resolve_wait` is not a
  successful replay. Read the execution and events instead of retrying the
  write. Only step commits are idempotent by key.
- External effects are at-least-once. Choose a provider idempotency key, a
  query-by-reference check, or an intent-first step.
- Worker code and its isolation, provider credentials, and the tick schedule
  are deployment responsibilities.

[Recovery](../execution/recovery.md) ·
[Protocol journey](../execution/sequence.md) ·
[Lifecycle](lifecycle.md) ·
[Worked example](../../examples/README.md) ·
[Documentation index](../README.md)
