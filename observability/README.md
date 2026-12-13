# Observability assets

Dashboards, alert rules, and scrape configuration for running the
KasiTek Execution server. Runbooks live in
[`docs/operations/runbooks.md`](../docs/operations/runbooks.md).

## Metrics source

`GET /metrics` exposes four process counters (no labels):

| Metric | Meaning |
|---|---|
| `engine_http_requests_total` | HTTP requests handled |
| `engine_executions_total` | Submit requests handled, top-level and child routes (counted before the engine call) |
| `engine_steps_total` | Step commit requests handled (counted before dedupe or failure) |
| `engine_leases_total` | Leases actually granted (per-step and run-session routes; a no-work poll is not counted) |

Counters are process-local and reset on restart — always use `rate()` /
increases in queries and alerts, never absolute comparisons across restarts.
With more than one replica each pod reports its own counters, so aggregate
across targets. The counter endpoint is unauthenticated; restrict it at the
network or ingress layer.

For traces, set `OTEL_EXPORTER_OTLP_ENDPOINT`; structured JSON logs go to
stderr either way. The exporter is initialized, but the server has almost no
tracing instrumentation today, so expect little or no span data.

## Prometheus scrape

```yaml
scrape_configs:
  - job_name: kasitek-execution
    metrics_path: /metrics
    static_configs:
      - targets: ["engine:8080"]   # per-deployment target; list every replica
```

Load `prometheus-alerts.yaml` via `rule_files`. The alert annotations point at
the `RB-001` and `RB-003` anchors in the runbooks.

## Grafana

Import `grafana-dashboard.json` (Dashboards → Import). Panels: up/down,
cumulative counters, per-second rates, steps-per-execution ratio.

## Known metric gaps

There are no labelled metrics yet (no per-status/per-error counters), so
alerts cannot distinguish failure modes beyond the patterns in
`prometheus-alerts.yaml`. There is also no queue-depth, lease-expiry or
tick-latency metric; a deployment that stops calling `/v1/admin/tick` shows
up as stalled executions, not as a direct signal. Adding labelled counters
(lease expiries, failures by code, purge counts) is the natural follow-up when
the first real deployments produce alert noise worth refining.
