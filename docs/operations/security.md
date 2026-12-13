# Security and limits

## Authentication and tenancy

- Setting `ENGINE_AUTH_TOKEN` requires `Authorization: Bearer <token>` on every
  `/v1` endpoint except `GET /v1/protocol`.
- Every request to an authenticated `/v1` endpoint must also send `x-tenant-id`,
  matching `ENGINE_TENANT_ID` (default `default`), whether or not a bearer token
  is configured.
- `/`, `/health`, `/ready`, `/metrics`, `/openapi.json`, `/ui`, `/ui/app.js`,
  `/ui/styles.css` and `/v1/protocol` are unauthenticated. Expose them only on
  the network you intend.
- V1 is **single-tenant per deployment**. The tenant key belongs to that
  deployment; multi-tenant keyrings are a later layer.
- Enable native TLS with `ENGINE_TLS_CERT` and `ENGINE_TLS_KEY`. Set
  `ENGINE_TLS_CLIENT_CA` to require client certificates at the handshake (see
  [mTLS client certificates](#mtls-client-certificates)).
- Terminating TLS at a reverse proxy is supported, but the engine then sees no
  client certificate. The proxy must enforce mTLS itself; bearer-token,
  tenant and worker-signature checks still run inside the engine.
- The run inspector at `/ui` is a static page with no server-side session. It
  keeps the token and tenant you type into browser `localStorage` and sends
  them with its `/v1` fetches. Protect `/ui` with the same network boundary as
  the API: anyone who can load it can also call the API.

## Signed workers

When `ENGINE_WORKER_SECRET` is set, every `/v1/worker/*` request must include:

```text
x-worker-id: <worker id>
x-worker-timestamp: <unix milliseconds>
x-worker-signature: <hex HMAC-SHA256(secret, timestamp + "\n" + "POST" + "\n" + path + "\n" + worker_id)>
```

A timestamp more than five minutes away from the server clock (past or future)
is rejected. The Rust and TypeScript clients sign automatically when configured
with the worker secret. TLS protects the body; the HMAC binds identity, path,
and time.

## Payload protection

- `ENGINE_REDACT_PATTERNS` adds comma-separated regexes. Defaults redact bearer
  tokens, email addresses, and common `key=value` secrets.
- `ENGINE_TENANT_KEY` is a 32-byte hex key. When set, the server encrypts these
  fields with AES-256-GCM and decrypts them when building a response:
  worker step input/output (`/v1/worker/steps` and the run-session step and
  batch routes), terminal output (`/complete`), state values
  (`/v1/worker/state`) and approval request text (`/suspend`).
- Redaction also applies to those fields. Root execution input is redacted but
  not encrypted because it participates in the idempotency comparison.
- The current write paths do **not** encrypt wait resolutions (approval
  decision data, signal payloads, child results) or queued signal payloads;
  they are stored as supplied. Error strings and event metadata are also
  stored without encryption. Keep secrets out of those fields, or encrypt at
  the caller.
- Keep large artifacts in private object storage and pass references.

### Key rotation

Set `ENGINE_TENANT_KEYS=k1:<hex>,k2:<hex>` and
`ENGINE_TENANT_ACTIVE_KEY_ID` to encrypt with a keyring. New envelopes are
v2 and carry their `kid`; legacy v1 envelopes decrypt with the `legacy`
key (a single `ENGINE_TENANT_KEY` is migrated to that kid automatically).

Rotation procedure:

1. Deploy with both keys in the ring, old key active — reads keep working,
   writes still use the old key.
2. Switch `ENGINE_TENANT_ACTIVE_KEY_ID` to the new kid and redeploy —
   new writes use the new key; old payloads still decrypt.
3. After confirming no legacy envelopes remain in flight (all retained
   executions written after the switch), remove the old key from the ring.

Do not roll back to a pre-keyring binary after v2 envelopes exist: it cannot
read them. Cloud KMS integration is a future loader for the same keyring
spec (keys are resolved at startup today).

## Abuse limits

- HTTP request bodies are capped at 1 MiB.
- At most 64 requests are processed concurrently.
- A per-process rate limit allows 600 authorized requests per minute; each
  replica counts separately. The API returns `429 RATE_LIMITED` beyond that.
  Configure it with `ENGINE_RATE_LIMIT_PER_MINUTE` (`0` disables the limit for
  isolated benchmarks or tests).
- Use a reverse proxy for per-IP and per-tenant limits in production.

## Observability

- `/metrics` exposes Prometheus text counters.
- Logs are structured JSON; `RUST_LOG` controls verbosity.
- `OTEL_EXPORTER_OTLP_ENDPOINT` adds an OTLP/HTTP trace exporter.

## Audit and retention

- State-changing transitions append an event with a timestamp to the `events`
  table, which is append-only. A duplicate step commit returns the stored
  record without a new event, while a repeated `cancel` or `pause` can append
  an event without changing state. Use execution status, not event count, to
  decide what happened.
- `POST /v1/admin/purge` removes terminal executions and their journal after the
  retention window.
- Back up and restore with the database operator's tooling; see
  [backup and restore](backup-restore.md).

## Approval waits and escalation

Approval waits are two-stage and never auto-decide:

1. **`reminder_at`** — at this time the engine emits `WaitReminder` once,
   nudging the original approver. The wait stays pending.
2. **`escalate_at`** — at this time the engine emits `WaitEscalated` once,
   carrying `escalation_target` (a role/group string such as `ops-lead`).
   The host/server is responsible for notifying that target; whether a
   second approver is required is host policy (see the runtime's approval
   policy), not an engine decision.

Both stages fire exactly once per wait (persisted flags), only while the
execution is still `Waiting`, and resolving the wait before a deadline
suppresses the later stages. Deadlines are evaluated only when the engine
ticks; no server request triggers a tick. Schedule `POST /v1/admin/tick`
(or `kasitek-execution tick` for a SQLite store) if you rely on reminders,
escalations or timers.

## Effect reconciliation

A worker can crash *after* an external effect (charge, email, refund) is
applied but *before* the step commit lands. On resume the journal has no
record of the step, so the effect would run again unless the host
reconciles first. The engine cannot make a non-idempotent provider safe by
itself; hosts choose one of these policies per effect:

| Provider type | Policy |
|---|---|
| Accepts an idempotency key | Pass `effectIdempotencyKey(executionId, opId)` (TS) / `effect_idempotency_key(...)` (Rust) — stable across resumes because op ids are deterministic. Re-execution presents the same key and the provider dedupes. |
| Queryable by key/reference | Before re-executing, query the provider with the same key. If it applied, `commitStep` with the provider's result instead of executing again. |
| Neither | **Checkpoint intent first**: commit a step (kind `effect_intent`) describing the intended effect *before* calling the provider, then commit the result step. On resume, an intent with no result step means "outcome unknown" — surface it for an operator decision; do not auto-retry. |

The durable adapter already handles the safe case (step committed → replayed
from journal without re-executing). The remaining window is exactly
effect-applied-but-not-committed, which only the host/provider can close
with the policies above.

## mTLS client certificates

Set `ENGINE_TLS_CLIENT_CA` (PEM CA bundle) together with `ENGINE_TLS_CERT` /
`ENGINE_TLS_KEY` and the server requires client certificates chaining to
that CA at handshake time: no certificate or a certificate from another CA
fails the connection before any HTTP request is served. Bearer-token,
tenant, and worker-signature checks still apply on top. Issue per-tenant
client certificates from the deployment's CA; rotate by adding the new CA
to the bundle and redeploying.

## Known gaps
- Cloud KMS-backed key loading is not implemented; keys come from env config
  (see Payload protection).
- Wait resolutions and queued signals are not encrypted (see Payload
  protection).
- There is no automatic ticker. Lease expiry, retry promotion, timers and
  approval reminders advance only when `/v1/admin/tick` or the CLI `tick`
  command runs.
- Redaction is best-effort; the runtime must not emit secrets.
