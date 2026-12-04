# Concepts and guarantees

> Status: proposed v0.1. Validate against implementation as it evolves.

| Concept | Meaning |
|---|---|
| Execution | Durable logical workload identity |
| Run | Engine-owned execution of a workload; not a conversation or session |
| Conversation / session | Agent Server-owned messages, tree, active agent and SSE projection |
| Operation | Unit of recorded progress or work |
| Attempt | One assignment of a logical operation to a worker |
| Lease / fencing token | Candidate mechanism to reject stale ownership |
| Ready work | Work eligible for scheduling |
| Wait | Persisted condition that can become eligible later |
| Journal / checkpoint | Candidate representations of committed progress |
| Idempotency key | Stable identity used to deduplicate a request or effect |

Specify acceptance durability, ordering, cancellation, retry and delivery semantics before making performance claims. Engine-internal deduplication does not imply exactly-once external effects. The consistency and replication model must be explicitly documented.

The engine leases/invokes runs and journals steps once per step boundary, never per token. The Agent Server owns conversation messages, session trees and token streaming; the engine receives opaque step payloads/references. See [ADR 0012](../decisions/0012-run-invocation-and-ownership.md).

[Documentation index](../README.md)
