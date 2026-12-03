# Dependency architecture

> Status: proposed v0.1. Validate against implementation as it evolves.

Use a Rust workspace with candidate boundaries for contracts/domain types, engine core, storage adapters and server transport. The core consumes ports, not concrete database or network implementations. A possible embedded host uses the same core without the server layer.

A language-neutral protocol lets TypeScript and future SDKs interact without sharing Rust types directly. Version the wire format, error model and compatibility policy. The SDK must not require the agent runtime.

Check dependency cycles and forbidden imports in CI. Keep asynchronous I/O and persistence details at explicit interfaces where practical; avoid abstraction overhead until measured.

## Diagram

![Dependency architecture](../diagrams/06-dependencies.svg)

[Editable Mermaid source](../diagrams/06-dependencies.mmd) · [Documentation index](../README.md)
