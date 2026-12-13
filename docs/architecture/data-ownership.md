# Durable data and ownership

The engine is authoritative for execution records. The application is
authoritative for its own domain records, prompts, conversations and provider
effects. The boundary is the execution id and the opaque step payloads.

## Who writes what

| Value | Writer | Store and location | Lifetime and authority |
|---|---|---|---|
| Execution record: id, workload name and version, input, status, attempts, steps, waits, signals, result, budget, usage, `paused`, parent/root ids and depth | Engine, inside `Store::insert` or `Store::update` | `executions.state_json`, with `status`, `paused`, `created_at` and `workload_*` copied into columns | Until the execution is purged. The engine is the only authority for status and transitions. |
| Committed step: key, kind, input, output, attempt id, fencing token, commit time | Worker request, accepted and stamped by the engine after a lease check | `steps.record_json`, keyed by `(execution_id, step_key)` | Until purge. The worker chooses the key; the engine owns the record. |
| Attempt history: attempt id, worker, token, start, end, outcome | Engine on lease and on attempt end | `attempts.record_json` | Until purge. One execution records many attempts. |
| Current wait: id, op id, kind and deadlines, originating attempt | Engine in `suspend`, `resolve_wait` or `tick` | `waits.wait_json`, one row per execution | Until resolved or cancelled. A cancelled execution drops its wait without a wait step. |
| Pending signals: name and payload queue | Engine in `signal` when no matching wait exists | `signals` rows, `(execution_id, sequence)` | Consumed once by a later matching wait, or purged with the execution. No delivery id, so a caller retry can enqueue a duplicate. |
| Execution events: accepted, ready, leased, heartbeat, step, wait, signal, retry, lease expiry, terminal, pause, state, budget | Engine, in the same transaction as the state change | `events.event_json` with a per-execution `sequence` | Append-only until purge. `GET /v1/executions/:id/events` replays them once, not as a live tail. |
| Idempotency key → execution id | Engine on top-level submit | `idempotency_keys` | Until that execution is deleted. Child submission does not consult it. |
| Workload contracts: workload, version, expected step keys and kinds | Operator or host through `POST /v1/workloads/:name/versions/:version/contract` | `workload_contracts.contract_json` | Until replaced or the database is discarded. A contract informs deploy impact; it is not checked at step commit. |
| Encrypted step, result, state and approval-request payloads | Server `PayloadCodec` before the store sees them | Same columns as the plaintext value, as a `$encrypted` envelope with `kid` | Decrypted at the API boundary. Losing every key ring entry makes retained payloads unreadable. |
| Bearer token, tenant id, worker secret, payload keys | Deployment configuration (environment or secret) | Server process memory; not in the database | For the life of the process. The server checks the token and tenant on each authorized request, checks the worker secret when signing is required, and uses the payload keys in the codec. |
| Process counters: requests, executions, steps, leases | Server | In-memory `Metrics` | Reset on restart; `/metrics` is not an audit trail. |
| Conversations, messages, session tree, active agent, prompts, model/provider state, token streaming and any application-facing event stream | Application or Agent Server | Outside this repository | Owned by the application. The engine receives opaque step inputs and outputs, not conversations; its own SSE route replays engine events, not application state. |
| Provider effects and their reconciliation records | Worker, host or provider | External system | Outside the engine. No engine symbol records an effect; deduplication is the provider or host policy. |
| Derived dashboards, caches and external projections | Whoever builds them | Outside the engine | May lag. They are not the execution of record. |

## What the API returns

The HTTP API reads the committed execution record and the committed event rows
through the same store the engine writes. It does not read a separate
projection, so a status or step read reflects the last committed transaction.
The only lag in this path is a consumer that builds its own copy.

`GET /v1/executions/:id/events` returns persisted events as a finite SSE replay,
with `?after=<n>` skipping the first `n`. Subscribing does not create a live
feed; to follow a run, poll the execution or reconnect to the replay.

## Authentication is enforced here

The engine does not hand authentication to the application. `authorize` in
`kasitek-execution-server` checks `Authorization: Bearer` when
`ENGINE_AUTH_TOKEN` is set, and always checks `x-tenant-id` against
`ENGINE_TENANT_ID`. Worker routes can additionally require an HMAC signature
over the method, path, timestamp and worker id when `ENGINE_WORKER_SECRET` is
set. What remains outside is identity issuance, who may hold a token, and
per-workload grants: one token authorizes the whole API of that deployment.

## Retention and destruction

`DELETE /v1/executions/:id` removes a terminal execution and its steps,
attempts, waits, signals, events and idempotency keys. `POST /v1/admin/purge`
removes terminal executions older than a cutoff. Workload contracts survive
both. Backups and restore checks are in
[backup and restore](../operations/backup-restore.md).

Payload redaction and encryption change what a database reader can see, not who
is allowed to call the API; see [security](security.md) and
[security and limits](../operations/security.md).

[System context](context.md) ·
[Component map](components.md) ·
[Security boundaries](security.md) ·
[Concepts](../architecture/concepts.md) ·
[Documentation index](../README.md)
