# ADR 0011: Tenant payload protection, signed workers, and OTel

> Status: accepted · 4 December 2026

## Context

The V1 hardening pass left four operational gaps: journal payloads were only
redacted by convention, workers were authenticated but not individually signed,
the server had no TLS mode, and traces were JSON-only.

## Decision

- **Redaction hooks:** every ingress payload (root input, step input/output,
  signals, state, waits, resolutions) passes through configurable regex
  redaction. Defaults cover bearer tokens, email addresses, and common
  `key=value` secrets.
- **Journal encryption:** when `ENGINE_TENANT_KEY` is a 32-byte hex key, step
  inputs/outputs, results, state values, and approval requests are stored as
  AES-256-GCM envelopes (`$encrypted: v1`). The API decrypts on read.
- **Single tenant per deployment:** the active key belongs to `ENGINE_TENANT_ID`.
  A future keyring can map multiple tenants without changing the envelope.
- **Signed worker requests:** when `ENGINE_WORKER_SECRET` is set, every
  `/v1/worker/*` request must carry `x-worker-id`, `x-worker-timestamp`, and
  `x-worker-signature`. The signature is HMAC-SHA256 over
  `timestamp\nPOST\npath\nworker_id`; timestamps are valid for five minutes.
  Rust and TypeScript clients sign automatically.
- **TLS:** `ENGINE_TLS_CERT` and `ENGINE_TLS_KEY` switch the server to rustls.
  mTLS/client certificates remain a reverse-proxy or next-version concern.
- **OTel:** `OTEL_EXPORTER_OTLP_ENDPOINT` adds an OTLP/HTTP trace exporter on top
  of structured JSON logs.
- **Approval reminders:** approval waits accept `reminder_at` and
  `escalation_target`; `tick` emits `WaitReminder` once.
- **Budget reservations:** parents reserve child budget atomically before a
  child is inserted; child usage rolls up and the reservation is released on
  terminal completion, failure, or cascade cancellation.

## Consequences

- Root input is redacted but not encrypted because it participates in
  idempotency comparison; step payloads and state are encrypted.
- HMAC covers identity, path, and time, not the body; TLS protects body
  integrity and confidentiality.
- The server remains single-tenant; multi-tenant keyrings are an extension.
- Redaction patterns are best-effort; the runtime should still avoid emitting
  secrets.
- OTel export requires a collector; without it, JSON logs remain the source of
  truth.

## Verification

- `engine-server` unit tests: encrypt/decrypt and redaction.
- HTTP tests: signed workers enforced, payload redaction/encryption at rest.
- Core tests: approval reminder fires once; child reservations reject
  over-reservation and roll usage up.
- `scripts/verify.sh` covers fmt, clippy, tests, PostgreSQL, and the TypeScript
  SDK.
