# Security and limits

## Authentication and tenancy

- The server accepts `Authorization: Bearer <token>` when `ENGINE_AUTH_TOKEN` is
  set.
- Every authorized request must send `x-tenant-id`, matching `ENGINE_TENANT_ID`.
- V1 is **single-tenant per deployment**. The tenant key belongs to that
  deployment; multi-tenant keyrings are a later layer.
- Terminate mTLS at a reverse proxy when client certificates are required.
- Enable native TLS with `ENGINE_TLS_CERT` and `ENGINE_TLS_KEY`.
- The UI is static and unauthenticated; its API calls use the token the operator
  enters. Protect the UI with the same network boundary as the API.

## Signed workers

When `ENGINE_WORKER_SECRET` is set, every `/v1/worker/*` request must include:

```text
x-worker-id: <worker id>
x-worker-timestamp: <unix milliseconds>
x-worker-signature: <hex HMAC-SHA256(secret, timestamp + "\n" + "POST" + "\n" + path + "\n" + worker_id)>
```

Timestamps older than five minutes are rejected. The Rust and TypeScript
clients sign automatically when configured with the worker secret. TLS protects
the body; the HMAC binds identity, path, and time.

## Payload protection

- `ENGINE_REDACT_PATTERNS` adds comma-separated regexes. Defaults redact bearer
  tokens, email addresses, and common `key=value` secrets.
- `ENGINE_TENANT_KEY` is a 32-byte hex key. When set, step inputs/outputs,
  results, state values, and approval requests are stored as AES-256-GCM
  envelopes and decrypted at the API boundary.
- Root execution input is redacted but not encrypted because it participates in
  idempotency comparison.
- Keep large artifacts in private object storage and pass references.

## Abuse limits

- HTTP request bodies are capped at 1 MiB.
- At most 64 requests are processed concurrently.
- A process-wide rate limit allows 600 authorized requests per minute; the API
  returns `429 RATE_LIMITED` beyond that. Configure it with
  `ENGINE_RATE_LIMIT_PER_MINUTE` (`0` disables the limit for isolated benchmarks
  or tests).
- Use a reverse proxy for per-IP and per-tenant limits in production.

## Observability

- `/metrics` exposes Prometheus text counters.
- Logs are structured JSON; `RUST_LOG` controls verbosity.
- `OTEL_EXPORTER_OTLP_ENDPOINT` adds an OTLP/HTTP trace exporter.

## Audit and retention

- Every committed transition is an event with a timestamp in the `events` table.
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
suppresses the later stages. Deadlines are evaluated when the engine ticks
(`tick()` / lease expiry path); operators driving long-lived waits should
tick regularly or rely on request-driven ticks.

## Known gaps

- mTLS client certificates are terminated at the proxy; the Rust server enables
  TLS but not client-CA verification.
- Per-tenant key rotation and multi-tenant keyrings are not implemented.
- Redaction is best-effort; the runtime must not emit secrets.
