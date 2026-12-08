# Dependency architecture

> Status: proposed v0.1. Validate against implementation as it evolves.

Use a Rust workspace with candidate boundaries for contracts/domain types, engine core, storage adapters and server transport. The core consumes ports, not concrete database or network implementations. A possible embedded host uses the same core without the server layer.

A language-neutral protocol lets TypeScript and future SDKs interact without sharing Rust types directly. Version the wire format, error model and compatibility policy. The SDK must not require the agent runtime.

## Worker SDK boundary

- `@kasitek/agent-runtime` is the worker execution SDK.
- The engine worker SDK/adapter is the internal bridge between the runtime loop
  and the engine's run protocol.
- The public server client SDK is derived from the Agent Server OpenAPI contract,
  not from engine internals.
- The worker protocol is run-oriented: register, lease/invoke a run, heartbeat,
  stream or batch journal appends, complete/fail/suspend. Per-step HTTP is a
  debug/legacy surface, not the target.

See [ADR 0012](../decisions/0012-run-invocation-and-ownership.md).

Check dependency cycles and forbidden imports in CI. Keep asynchronous I/O and persistence details at explicit interfaces where practical; avoid abstraction overhead until measured.

## Diagram

![Dependency architecture](../diagrams/06-dependencies.svg)

[Editable Mermaid source](../diagrams/06-dependencies.mmd) · [Documentation index](../README.md)
