# Execution protocol journey

> Status: proposed v0.1. Validate against implementation as it evolves.

The client receives an execution ID after durable acceptance. A worker obtains an assignment through the candidate dispatch protocol and reports an outcome with its attempt identity. The engine records progress and advances the execution. Clients observe committed status through query or events.

Push, pull and hybrid dispatch should share a common workload and semantics in experiments. Define what acknowledgement means at each hop; test duplicate submit, duplicate result, out-of-order result, disconnect after commit and reconnect after timeout. A transport timeout does not prove the operation failed.

## Diagram

![Execution protocol journey](../diagrams/04-sequence.svg)

[Editable Mermaid source](../diagrams/04-sequence.mmd) · [Documentation index](../README.md)
