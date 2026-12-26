# Operations

Start with the task you are doing. The supported production shape is one engine
per tenant; see the [deployment blueprint](deployment-blueprint.md).

- [Backup, restore, and retention](backup-restore.md)
- [Security and limits](security.md) — auth, signed workers, TLS/mTLS, payload
  encryption scope, and request limits
- [Store equivalence (SQLite/PostgreSQL)](store-equivalence.md)
- [Runbooks](runbooks.md) — alerts in `observability/prometheus-alerts.yaml`
  mapped to operator actions
- [Deployment blueprint](deployment-blueprint.md) — hard-separated one-tenant
  shape (provision → verify → upgrade → teardown)
- [Soak & chaos testing](soak-testing.md) — durability harness: short smoke,
  overnight, and 24 h staging runs
- [Helm chart](../../charts/execution/README.md) — install, upgrade, and
  multi-replica constraints
- [Observability assets](../../observability/README.md) — scrape config,
  dashboards, and alert rules
- [Verification map](../verification/test-strategy.md) — which suite covers what
- [Releasing and dry-run procedure](releasing.md) — validation, packaging, publication, and retries

## Runtime endpoints

Public endpoints do not need a token. Everything else under `/v1` uses
`Authorization: Bearer <token>` when `ENGINE_AUTH_TOKEN` is set, plus
`x-tenant-id`; signed worker routes also need the worker HMAC headers. See
[security and limits](security.md).

| Endpoint | Auth | Purpose |
|---|---|---|
| `/health` | none | Liveness. |
| `/ready` | none | Store reachable (runs a store query). |
| `/metrics` | none | Four process-local Prometheus counters. |
| `/ui` (and `/`) | none | Static run inspector; enter the token and tenant in the page. Its `/v1` calls use them. |
| `/openapi.json` | none | Served API description (incomplete relative to the router). |
| `/v1/protocol` | none | Protocol version advertisement for worker negotiation. |
| `/v1/*` (other) | bearer when configured, plus `x-tenant-id` | API, including `/v1/admin/tick` and `/v1/admin/purge`. |

Nothing calls `/v1/admin/tick` automatically. Schedule it if you depend on
lease expiry, retries, timers, or approval reminders.
