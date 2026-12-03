# Benchmark methodology

> Status: proposed v0.1. Validate against implementation as it evolves.

Measure durable executions/second, p50/p95/p99 scheduling and completion latency, CPU per completed operation, RSS per active/suspended execution, idle footprint, maximum sustainable concurrency, backlog growth and recovery time. Include failed/duplicate operations and durability violations. Use no-op, fixed-I/O, multi-step, timer, burst and crash workloads. Compare equivalent persistence and acknowledgement semantics; include worker and storage costs.

## Reproducibility
Pin commits, runtime versions, hardware, deployment settings, dataset and random seeds where relevant. Warm up, repeat trials, report sample counts and distributions, and retain raw machine-readable results. Avoid comparing different guarantees or hiding error rates. Use a dedicated measurement environment for release claims; CI smoke checks are not authoritative performance measurements. Record results under `benchmarks/` only after an actual experiment.

[Documentation index](../README.md)
