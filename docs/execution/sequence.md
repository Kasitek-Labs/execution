# Protocol journey

Two transport surfaces exist. The per-step routes are what the shipped Rust and
TypeScript clients call today. The run-session routes are a tested HTTP layer
over the same engine, but neither client uses them. This page separates the two
and then states what an acknowledgement proves.

All authorized routes require the bearer token when configured and always the
matching `x-tenant-id`. Worker routes under `/v1/worker/*` also require the HMAC
headers when `ENGINE_WORKER_SECRET` is set. Request and response bodies are JSON;
`lease_ms` and `fencing_token` are JSON numbers.

## A. Per-step journey (shipped clients)

```text
host            server                         store
 |  POST /v1/executions ------------------------> insert Ready + events
 |<---------------------------- 200 execution
worker
 |  POST /v1/worker/lease -----------------------> claim_next
 |<---------------------------- 200 lease | null
 |  GET  /v1/executions/:id/steps/:key ----------> read step
 |<---------------------------- 200 record | null
 |  POST /v1/worker/steps -----------------------> update step + event
 |<---------------------------- 200 step record
 |  POST /v1/worker/heartbeat -------------------> update expiry + event
 |<---------------------------- 200 lease
 |  POST /v1/worker/complete --------------------> update Completed + event
 |<---------------------------- 200 execution
```

The exact calls:

| Step | Request | Success response |
|---|---|---|
| Protocol probe (optional, unauthenticated) | `GET /v1/protocol` | `{supported_versions:[1], preferred_version:1, minimum_supported_version:1}` |
| Registration (optional) | `POST /v1/worker/register` with `worker_id`, `capabilities`, optional `protocol_version` | The negotiated version and an echo of the worker id and capabilities. Nothing is stored. |
| Submit | `POST /v1/executions` | The execution, committed as `ready` |
| Lease | `POST /v1/worker/lease` with `worker_id`, `lease_ms` | A `Lease`, or `null` if no execution is eligible |
| Replay check | `GET /v1/executions/:id/steps/:key` | The committed `StepRecord`, or `null` |
| Commit | `POST /v1/worker/steps` with `lease`, `key`, `kind`, `input`, `output` | The `StepRecord` |
| Renew | `POST /v1/worker/heartbeat` with `lease`, `lease_ms` | The `Lease` with the new `expires_at` |
| Suspend | `POST /v1/worker/suspend` with `lease`, `op_id`, `wait` | `Waiting` with a wait id, or `Resolved` with the wait step |
| Complete or fail | `POST /v1/worker/complete` or `/fail` | The terminal or retry-waiting execution |

Rust: `lease`, `heartbeat`, `commit_step`, `complete`, `fail` and `suspend` in
`crates/kasitek-execution-client/src/lib.rs` use `/v1/worker/lease`,
`/v1/worker/heartbeat`, `/v1/worker/steps`, `/v1/worker/complete`,
`/v1/worker/fail` and `/v1/worker/suspend`. The TypeScript client at
`sdk/typescript/src/client.ts` calls the same paths. Neither calls a
`run-sessions` route.

## B. Run-session journeys (tested HTTP surface)

| Request | Behavior |
|---|---|
| `POST /v1/worker/run-sessions/lease` with `worker_id`, `lease_ms`, `wait_ms` | Repeats `Engine::lease` every 250 ms until work appears, `wait_ms` reaches its clamp of 30 seconds, or `wait_ms` is 0. Returns a `Lease` or `null`. |
| `POST /v1/worker/run-sessions/:id/heartbeat` | Extends the lease, after checking that `lease.execution_id` equals the path `:id` (`403` otherwise). The HMAC signature covers the concrete path. |
| `POST /v1/worker/run-sessions/:id/steps` | Commits one step, with the same lease check and payload protection. |
| `POST /v1/worker/run-sessions/:id/steps/batch` | Commits a list of steps in one `Store::update`, one event per newly committed key. |
| `POST /v1/worker/run-sessions/:id/complete` | Completes under the lease. |
| `POST /v1/worker/run-sessions/:id/fail` | Fails under the lease. |
| `POST /v1/worker/run-sessions/:id/suspend` | Suspends on a wait. |

The run-session surface is a lease surface over an execution, not a conversation
or a stream. The tested cases are
`run_session_lease_long_polls_when_no_work_exists` and
`batch_commit_registration_and_protocol_trace` in
`crates/kasitek-execution-server/tests/http.rs`. Run-session heartbeat, single
step, complete, fail and suspend have handlers but no dedicated test. No client
method calls these routes, so treat the per-step journey as the shipped default.

## C. What an acknowledgement proves

| Call | A 2xx response proves | A transport timeout does **not** prove |
|---|---|---|
| Submit | The store committed `Ready`, the input and the `Accepted` and `Ready` events. | Whether the execution was created. If the first request committed, reusing the id returns `409 CONFLICT`; reusing the idempotency key with the same workload and input returns the original. |
| Lease | An attempt exists with a new attempt id and fencing token, the execution is `Running`, and a `Leased` event was written. | That no lease was granted. A timeout can hide a granted lease that will expire unused. |
| Replay read | The returned record is the committed step, or absent for `null`. | Nothing about writes; reads are safe to retry. |
| Step commit | The record and a `StepCommitted` event committed together, unless the key already existed, in which case the stored record was returned with no new event. | That the step did not commit, or that the handler did not already run. Check `GET /v1/executions/:id/steps/:key` before re-running. |
| Heartbeat | The stored expiry was extended from the server's clock. | Whether the extension landed. Until the old expiry passes, the lease may still be valid. |
| Suspend | The attempt ended `Suspended` and the execution became `Waiting`, or the wait resolved immediately with a committed wait step. | Whether the wait exists. Read the execution to find the current wait id before resolving. |
| Complete / fail | The terminal or `RetryWaiting` transition and its event committed. | That the call failed. A retry of `complete` returns `409 INVALID_TRANSITION`; read status instead. |
| Resolve wait | The wait step committed and the execution became `Ready`. | That the wait is still current. A duplicate is `409 INVALID_TRANSITION` or `409 CONFLICT`. |
| Signal | A matching wait resolved, or the payload was queued for a later wait of that name. | Whether a signal was queued more than once. There is no delivery id. |
| Cancel | `Cancelled` committed, a wait was dropped and non-terminal children were visited. | Whether every child was cancelled; the cascade is not one transaction. Read the tree. A repeat appends another event. |
| Admin tick | One pass returned the events it produced. | Which executions advanced, or that none did. A store error stops the pass part-way. |
| Event replay | The persisted events from the request's `after` cursor were returned. The response then ends. | That the run is finished or that more events will not appear later. |

Error responses carry `{"error":{"code","message"}}`. The codes that matter for
retry decisions are `INVALID_TRANSITION`, `STALE_ATTEMPT`, `LEASE_EXPIRED`,
`TERMINAL`, `IDEMPOTENCY_CONFLICT` and `CONFLICT`, all HTTP 409;
`UNAUTHORIZED` 401; `FORBIDDEN` 403; `RATE_LIMITED` 429; `PROTOCOL_MISMATCH`
426; `UNSUPPORTED_SCHEMA_VERSION` 422.

A timeout at any hop is an unknown outcome, not a failure. The recovery rule is
to read the execution, step or event cursor, then act on committed state; see
[crash recovery](recovery.md).

[Execution flow](execution-flow.md) ·
[Lifecycle](lifecycle.md) ·
[Effect reconciliation](../operations/security.md#effect-reconciliation) ·
[Documentation index](../README.md)
