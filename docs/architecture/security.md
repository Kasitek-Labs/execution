# Security boundaries

The engine enforces request identity and data handling at the HTTP boundary. It
does not sandbox workload code, manage users or isolate tenants inside one
deployment. This page states which side owns which control; the policy,
rotation procedure and reporting route live in
[security and limits](../operations/security.md) and
[`SECURITY.md`](../../SECURITY.md).

## Enforced by the engine

| Control | Behavior |
|---|---|
| Bearer token | When `ENGINE_AUTH_TOKEN` is set, every authorized route requires an exact `Authorization: Bearer <token>` match. `/health`, `/ready`, `/v1/protocol`, `/metrics`, `/openapi.json` and the static inspector assets are served without it. |
| Tenant header | Unless `ENGINE_TENANT_ID` is configured empty, every authorized route also requires `x-tenant-id` to match it exactly. One deployment is one tenant; a token is not scoped to a workload. |
| Worker signature | With `ENGINE_WORKER_SECRET`, every `/v1/worker/*` route requires `x-worker-id`, `x-worker-timestamp` and an HMAC-SHA256 `x-worker-signature` over `timestamp`, method, path and worker id. A timestamp more than five minutes from the server clock is rejected. The server compares the signature in constant time. |
| Transport | `ENGINE_TLS_CERT` and `ENGINE_TLS_KEY` enable TLS on the listener. Adding `ENGINE_TLS_CLIENT_CA` makes the handshake require a client certificate chaining to that CA; bearer, tenant and worker checks still apply on top. Without listener TLS, traffic to the port is plaintext unless a proxy terminates TLS in front. |
| Payload handling | Default regexes redact bearer-like strings, email addresses and common `key=value` secrets on ingress. With `ENGINE_TENANT_KEY` or `ENGINE_TENANT_KEYS`, step inputs/outputs, results, keyed state and approval requests are stored as AES-256-GCM envelopes and decrypted at the API boundary. Root input is redacted but not encrypted because it participates in idempotency comparison. |
| Request limits | Bodies are capped at 1 MiB, at most 64 requests are processed concurrently, and a process-wide rate limit allows 600 authorized requests per minute by default. All three are per process. |

The detailed env names and key-rotation steps are in
[security and limits](../operations/security.md). Key rotation uses `kid`
values in the v2 envelope; a binary without the key cannot read a v2 payload.

## Left to the deployment or host

- **Network boundary.** TLS termination, ingress policy, per-IP limits and
  protecting `/metrics` and the inspector UI. The inspector page loads without
  authentication; its API calls use the token an operator enters.
- **Identity lifecycle.** Issuing, distributing and rotating the bearer token,
  and deciding which people or services may hold it. There is no user directory,
  RBAC or per-workload grant in the engine.
- **Tenant separation.** Running one deployment per tenant with its own
  database, token and keys. The code validates one tenant id, not a tenant
  table.
- **Worker isolation.** The engine never executes workload code. CPU, memory,
  filesystem, network and provider-credential isolation belong to the worker
  host.
- **Key custody.** Environment and secret delivery, backups of the key ring, and
  the fact that losing a key makes retained encrypted payloads unreadable.
  Cloud KMS loading is not implemented.
- **Effect safety.** Fencing rejects stale state writes, not a provider call
  that already happened. Choose a reconciliation policy per external effect
  ([effect reconciliation](../operations/security.md#effect-reconciliation)).
- **Audit expectations.** The event table records committed transitions, but
  the server does not keep a durable audit log of admin calls or authentication
  failures.

## What the boundaries do not claim

- A valid token grants the whole API of that deployment; there is no read-only
  or workload-scoped role.
- Encryption protects payloads at rest and in a database dump. A caller with a
  valid token reads plaintext through the API.
- Encryption covers the fields the server passes through `PayloadCodec`: worker
  step commits, complete output, keyed state writes and the approval request on
  suspend. Root input is redacted only, and an approval decision posted to
  `/waits/:wait_id/resolve` is not passed through the codec by that handler.
- The HMAC proves the request came from a holder of the worker secret; it does
  not prove the worker is trustworthy or running the expected code.
- Process-wide limits do not provide fairness between tenants or workers.

Threat reporting and supported versions are in
[`SECURITY.md`](../../SECURITY.md). Deployment shape is in the
[deployment blueprint](../operations/deployment-blueprint.md).

[System context](context.md) ·
[Data ownership](data-ownership.md) ·
[Security and limits](../operations/security.md) ·
[Documentation index](../README.md)
