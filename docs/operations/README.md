# Operations

- [Backup, restore, and retention](backup-restore.md)
- [Security and limits](security.md)
- [Store equivalence (SQLite/PostgreSQL)](store-equivalence.md)
- [Runbooks](runbooks.md) — alerts in `observability/prometheus-alerts.yaml` mapped to operator actions

Runtime endpoints:

- `/health` — liveness
- `/ready` — store reachable
- `/metrics` — Prometheus text counters
- `/ui` — run inspector
