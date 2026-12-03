# Verification and roadmap

> Status: proposed v0.1. Validate against implementation as it evolves.

Start with one worker and durable acceptance; add step commit and retry; introduce timers, recovery and fencing; add capacity limits and parallel workers; evaluate distributed scheduling and storage. Each slice supports a deterministic generic handler plus a runtime integration scenario.

## Test pyramid
- Unit: domain rules and transitions with deterministic fixtures.
- Integration: actual adapters, persistence or protocol boundaries.
- End-to-end: a minimal Agent Server deployment using the runtime and engine.
- Fault injection: restart, disconnect, duplicate delivery and overload.
- Security: adversarial inputs, denied access and resource limits.
- Benchmark: regression comparison against a pinned baseline.

A slice is complete when its contract, tests, documentation and known limitations agree. Larger load tests run outside noisy PR environments. A failing correctness or security invariant blocks performance claims.

[Documentation index](../README.md)
