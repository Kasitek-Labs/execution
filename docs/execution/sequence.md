# Execution protocol journey

> Status: proposed v0.1. Validate against implementation as it evolves.

The client receives an execution ID after durable acceptance. A worker obtains an assignment through the candidate dispatch protocol and reports an outcome with its attempt identity. The engine records progress and advances the execution. Clients observe committed status through query or events.

Define what acknowledgement means at each hop; test duplicate submit, duplicate result, out-of-order result, disconnect after commit and reconnect after timeout. A transport timeout does not prove the operation failed.

## Target run-oriented journey

The worker protocol is not a chatty per-step HTTP loop. The engine leases or
invokes a **run**; the worker executes the runtime loop in-process and journals
model/tool/retrieval/approval steps through the SDK journal context, streamed or
batched over the run session. The engine commits the journal and advances the
run. Conversation messages and token streaming stay in the Agent Server; the
engine sees opaque step payloads and references. See
[ADR 0012](../decisions/0012-run-invocation-and-ownership.md).

## Diagram

![Execution protocol journey](../diagrams/04-sequence.svg)

[Editable Mermaid source](../diagrams/04-sequence.mmd) · [Documentation index](../README.md)
