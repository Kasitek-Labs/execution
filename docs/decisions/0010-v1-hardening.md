# ADR 0010: V1 hardening and release boundary

> Status: accepted · 4 December 2026

## Context

The engine now has durable semantics, two stores, an HTTP/worker API, clients,
an inspector, deploy-impact analysis, and agent primitives. V1 must be
operable by someone other than its author, with explicit limits and recovery
steps.

## Decision

- **Limits:** 1 MiB request bodies, 64 concurrent requests per process, and a
  process-wide 600 requests/minute authorization rate limit. Return `429` when
  exceeded.
- **Metrics:** `/metrics` exposes process counters for HTTP requests, submitted
  executions, committed steps, and granted leases.
- **Logs:** structured JSON tracing on the server (`RUST_LOG` controls level).
- **Retention:** `POST /v1/admin/purge` removes terminal executions and their
  journal before a timestamp.
- **Shutdown:** Ctrl-C triggers axum's graceful shutdown; workers drain through
  lease expiry.
- **Docs:** backup/restore, security/limits, API example, and `scripts/verify.sh`.
- **Auth:** bearer token + tenant header. TLS and signed workers are deployment
  or next-version concerns; do not expose the API directly.

## Known gaps for V1

Addressed after the initial hardening pass (see ADR 0011): OTLP trace export,
signed worker requests, optional server TLS, tenant payload redaction and
AES-GCM journal encryption, approval reminders, and atomic child budget
reservations.

Still absent: mTLS client-certificate verification in the Rust server (terminate
it at the proxy), per-tenant key rotation/multi-tenant keyrings, provider-level
effect reconciliation, and approval escalation delivery beyond the
`WaitReminder` event.

## Verification

- `engine-server/tests/http.rs` covers metrics and purge.
- `scripts/verify.sh` runs fmt, clippy, tests, server build, optional PostgreSQL
  conformance, and the TypeScript build/e2e.
- The V1 release is an internal milestone, not a versioned public release; the
  package remains `0.0.0` and unpublished.
