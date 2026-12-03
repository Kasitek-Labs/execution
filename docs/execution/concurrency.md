# Scheduling and concurrency

> Status: proposed v0.1. Validate against implementation as it evolves.

Admit work only when configured capacity permits. An illustrative scheduler tracks ready work, active attempts and waiting executions separately. Suspended work should not consume an active worker slot when its state is safely persisted. Apply tenant quotas, bounded queues and fairness rather than letting one workload monopolize resources.

Research queue structures, batching, work stealing or partitioning as appropriate, and push vs pull dispatch. Compare throughput, tail latency, fairness, starvation, memory per suspended run and overload behavior. Define how worker capacity is advertised and reclaimed; do not assume one worker equals one execution.

Start with a single scheduler and bounded worker slots; distribute only after a measured bottleneck or reliability requirement.

## Diagram

![Scheduling and concurrency](../diagrams/08-concurrency.svg)

[Editable Mermaid source](../diagrams/08-concurrency.mmd) · [Documentation index](../README.md)
