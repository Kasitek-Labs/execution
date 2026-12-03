# System context

> Status: proposed v0.1. Validate against implementation as it evolves.

The engine is a general-purpose Rust execution service. Clients submit opaque workload definitions or references, query state, signal or cancel executions. Workers execute application handlers through a worker protocol. The engine owns durable execution coordination, not application logic.

Agent Server and the agent runtime are only one possible consumer of the engine. Any application can submit non-AI workloads—such as payments, billing, data pipelines and scheduled jobs—directly through the client SDK using the same generic execution abstractions. The engine never needs model, conversation, agent or application-specific concepts.

A core library is a candidate internal boundary; a standalone service is the primary integration target. Public embedded mode remains an experiment, not a promised feature.

## Diagram

![System context](../diagrams/01-context.svg)

[Editable Mermaid source](../diagrams/01-context.mmd) · [Documentation index](../README.md)
