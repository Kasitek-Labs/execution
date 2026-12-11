# Observability assets

Dashboards, alert rules, and scrape configuration for running the
KasiTek Execution server. Runbooks live in
[`docs/operations/runbooks.md`](../docs/operations/runbooks.md).

## Metrics source

`GET /metrics` exposes four process counters (no labels):

| Metric | Meaning |
|---|---|
| `engine_http_requests_total` | HTTP requests handled |
| `engine_executions_total` | Executions submitted |
| `engine_steps_total` | Steps committed |
| `engine_leases_total` | Worker leases granted |

Counters are process-local and reset on restart — always use `rate()` /
increases in queries and alerts, never absolute comparisons across restarts.

For traces, set `OTEL_EXPORTER_OTLP_ENDPOINT`; structured JSON logs go to
stderr either way.

## Prometheus scrape

```yaml
scrape_configs:
  - job_name: kasitek-execution
    metrics_path: /metrics
    static_configs:
      - targets: ["engine:8080"]   # per-deployment target
```

Load `prometheus-alerts.yaml` via `rule_files`.

## Grafana

Import `grafana-dashboard.json` (Dashboards → Import). Panels: up/down,
cumulative counters, per-second rates, steps-per-execution ratio.

## Known metric gaps

There are no labelled metrics yet (no per-status/per-error counters), so
alerts cannot distinguish failure modes beyond the patterns in
`prometheus-alerts.yaml`. Adding labelled counters (lease expiries,
failures by code, purge counts) is the natural follow-up when the first
real deployments produce alert noise worth refining.
