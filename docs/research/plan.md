# Research plan

> Status: proposed v0.1. Validate against implementation as it evolves.

Study Restate, Temporal, Hatchet, DBOS, Inngest and Obelisk. Inspect dispatch, persistence, retry semantics and operational requirements at pinned versions. Compare equivalent guarantees; a non-durable baseline is useful but not equivalent to durable execution.

| Hypothesis | Experiment |
|---|---|
| Batch commits improve throughput | Vary batch size at fixed durability and measure tail latency |
| Suspended runs release resources | Increase waiting workload; measure memory and wake latency |
| Push/pull choice affects efficiency | Same worker capacity and work distribution; measure idle cost and throughput |
| Compact progress representation improves recovery | Compare journal and checkpoints across long runs and crashes |

## Research workflow
Record a question, competing designs, hypothesis, baseline, workload, acceptance criterion and result. Publish failures and limitations alongside improvements. No performance claim is accepted without reproducible measurements.

[Documentation index](../README.md)
