# Concepts and guarantees

> Status: proposed v0.1. Validate against implementation as it evolves.

| Concept | Meaning |
|---|---|
| Execution | Durable logical workload identity |
| Operation | Unit of recorded progress or work |
| Attempt | One assignment of a logical operation to a worker |
| Lease / fencing token | Candidate mechanism to reject stale ownership |
| Ready work | Work eligible for scheduling |
| Wait | Persisted condition that can become eligible later |
| Journal / checkpoint | Candidate representations of committed progress |
| Idempotency key | Stable identity used to deduplicate a request or effect |

Specify acceptance durability, ordering, cancellation, retry and delivery semantics before making performance claims. Engine-internal deduplication does not imply exactly-once external effects. The consistency and replication model must be explicitly documented.

[Documentation index](../README.md)
