# Operations

- [Backup, restore, and retention](backup-restore.md)
- [Security and limits](security.md)
- [Store equivalence (SQLite/PostgreSQL)](store-equivalence.md)
- [Runbooks](runbooks.md) — alerts in `observability/prometheus-alerts.yaml` mapped to operator actions
- [Deployment blueprint](deployment-blueprint.md) — hard-separated one-tenant shape (provision → verify → upgrade → teardown)
- [Soak & chaos testing](soak-testing.md) — durability harness: short smoke, overnight, and 24h staging runs

Runtime endpoints:

- `/health` — liveness
- `/ready` — store reachable
- `/metrics` — Prometheus text counters
- `/ui` — run inspector
