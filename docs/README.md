# Execution Engine documentation

> Proposed architecture v0.1 — design baseline, not an implementation or benchmark claim.

Start with system context and component architecture, then the execution flow and lifecycle. The diagrams are supporting views; these pages document responsibilities, invariants, trade-offs and validation.


## Architecture

- [System context](architecture/context.md)
- [Component architecture](architecture/components.md)
- [Dependency architecture](architecture/dependencies.md)
- [Concepts and guarantees](architecture/concepts.md)
- [Durable data and ownership](architecture/data-ownership.md)
- [Security and resource isolation](architecture/security.md)

## Execution

- [Execution flow](execution/execution-flow.md)
- [Execution protocol journey](execution/sequence.md)
- [Execution lifecycle](execution/lifecycle.md)
- [Scheduling and concurrency](execution/concurrency.md)
- [Crash recovery](execution/recovery.md)

## Research

- [Research plan](research/plan.md)

## Benchmarks

- [Benchmark methodology](benchmarks/methodology.md)

## Verification

- [Verification and roadmap](verification/test-strategy.md)

## Decisions

- [Architecture decisions](decisions/README.md)

## Contributing

- [Contributor guide to the architecture](contributing/documentation.md)

## Diagram sources

SVG and Mermaid source pairs live in `diagrams/`. The HTML atlas is an offline convenience view. Markdown is the editable documentation source.
