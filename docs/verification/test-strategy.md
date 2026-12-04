# Verification

> Status: proposed v0.1. Validate against implementation as it evolves.

## Test pyramid
- Unit: domain rules and transitions with deterministic fixtures.
- Integration: actual adapters, persistence or protocol boundaries.
- End-to-end: a minimal Agent Server deployment using the runtime and engine.
- Fault injection: restart, disconnect, duplicate delivery and overload.
- Security: adversarial inputs, denied access and resource limits.

## Replay and protocol evidence
- Audit runtime-generated IDs, timestamps and randomness; replay must use stable
  inputs or journaled values, never fresh values.
- Trace one run and assert one lease/invocation plus a streamed/batched journal
  session, not one HTTP request per step.
- Assert conversation/message/session state is absent from engine tables.
- Verify child-run parent/root/depth links, cascade cancellation and budget
  inheritance.
- Verify token streaming is server-side/ephemeral and only final messages and
  checkpoints are persisted.

A change is complete when its contract, tests, documentation and known limitations agree. A failing correctness or security invariant blocks performance claims.

[Documentation index](../README.md)
