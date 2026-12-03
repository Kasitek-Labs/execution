# Component architecture

> Status: proposed v0.1. Validate against implementation as it evolves.

| Component | Responsibility |
|---|---|
| Command gateway | Validate identity, request keys and commands |
| Coordinator | Enforce lifecycle transitions and attempt ownership |
| Scheduler | Select ready work, manage timers and fairness |
| Worker coordination | Assign work and track capacity / attempt identity |
| Capacity control | Bound queues, concurrency and resource use |
| Persistence | Commit state, progress and scheduling metadata |
| Read model / events | Expose status, results and observability |

Keep the engine core independent of concrete transport and storage. Define transaction boundaries and invariants before optimizing. The scheduler proposes work; a committed transition establishes ownership. Worker results are untrusted until authenticated and checked against the current attempt.

## Diagram

![Component architecture](../diagrams/02-components.svg)

[Editable Mermaid source](../diagrams/02-components.mmd) · [Documentation index](../README.md)
