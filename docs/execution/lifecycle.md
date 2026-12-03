# Execution lifecycle

> Status: proposed v0.1. Validate against implementation as it evolves.

Candidate logical states: accepted, ready, running, waiting, retry waiting, completed, failed and cancelled. Attempts have a separate lifecycle; a failed worker attempt need not fail the logical execution.

## Invariants
- Accepted durable work remains recoverable after process failure within the declared failure model.
- Only the current attempt may commit its result.
- Terminal settlement is monotonic; late results are rejected.
- Wait and wake transitions do not lose signals or timers.
- Cancellation and successful completion races have a documented winner.

Model transitions as a pure state machine where feasible; use property and concurrency tests to explore invalid transitions and races. Exact ordering and signal semantics remain open.

## Diagram

![Execution lifecycle](../diagrams/07-lifecycle.svg)

[Editable Mermaid source](../diagrams/07-lifecycle.mmd) · [Documentation index](../README.md)
