# Execution flow

> Status: proposed v0.1. Validate against implementation as it evolves.

A client submits a workload with a request identity. The engine validates and commits acceptance before acknowledging durable acceptance. Ready work becomes eligible, subject to limits. The scheduler assigns an attempt to a worker; the worker performs the operation and reports its outcome. The engine validates ownership and commits progress before exposing completion or advancing to the next operation.

Waiting operations become eligible on a timer, signal or dependency resolution. Retryable failures follow a bounded backoff policy; terminal failures settle the execution. Cancellation is a request until its transition is committed.

The exact dispatch and storage algorithms are open. Verify the full journey with a deterministic handler before implementing distributed scheduling.

## Diagram

![Execution flow](../diagrams/03-flow.svg)

[Editable Mermaid source](../diagrams/03-flow.mmd) · [Documentation index](../README.md)
