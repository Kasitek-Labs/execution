# Security and limits

## Authentication and tenancy

- The server accepts `Authorization: Bearer <token>` when `ENGINE_AUTH_TOKEN` is
  set.
- Every authorized request must send `x-tenant-id`, matching `ENGINE_TENANT_ID`.
- V1 is **single-tenant per deployment**. Multi-tenant keys and per-tenant
  encryption are a later layer.
- Terminate TLS at a reverse proxy or load balancer. Do not expose the admin or
  metrics ports directly to the public internet.
- The UI is static and unauthenticated; its API calls use the token the operator
  enters. Protect the UI with the same network boundary as the API.

## Payload and abuse limits

- HTTP request bodies are capped at 1 MiB by the server.
- The server admits at most 64 concurrent requests.
- A process-wide rate limit allows 600 authorized requests per minute; the API
  returns `429 RATE_LIMITED` beyond that.
- The engine stores opaque JSON. Keep secrets out of step inputs/outputs; the
  runtime's redaction layer should run before commit.
- Use private object storage and payload references for large artifacts.

## Audit and retention

- Every committed transition is an event with a timestamp in the `events` table.
- `POST /v1/admin/purge` removes terminal executions and their journal after the
  configured retention window.
- Back up and restore with the database operator's tooling; see
  [backup and restore](backup-restore.md).

## Known gaps

- Signed worker requests and mTLS are not implemented in V1; use network
  isolation and a bearer token.
- Per-tenant encryption keys, field-level PII redaction at rest, and data
  residency controls are not engine features yet.
- OTel export is not wired; the server emits structured JSON tracing that can be
  bridged by the deployment.
