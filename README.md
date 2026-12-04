# kasitek-execution-engine

An open-source, general-purpose durable execution engine written in Rust for distributed workloads, background jobs, payments, data pipelines, and AI agent workers.

> Design status: **proposed v0.1** — documentation baseline prior to initial implementation.

## Implementation

Current milestone: **Phase 0 + Phase 1** — workspace, architecture decisions, pure execution state machine, durable step journal, in-memory store, and deterministic simulation.

- Linear: [KasiTek Execution Engine — V1 Implementation](https://linear.app/kasitek/project/kasitek-execution-engine-v1-implementation-08231f027ab2)
- Stash note: `e74a2d2f-2e27-4a06-8472-25f9bdacada9`
- Crates: `engine-contracts`, `engine-core`, `engine-store-sqlite`, `engine-store-postgres`, `engine-server`, `engine-client`
- The engine is Rust. The TypeScript SDK is a worker-side client and `ExecutionAdapter`, not the engine.

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Documentation

- [Documentation index](docs/README.md)
- [Offline architecture atlas](docs/atlas.html)
- [System context](docs/architecture/context.md)
- [Execution lifecycle](docs/execution/lifecycle.md)
- [Architecture decisions](docs/decisions/README.md)
- [Crash recovery](docs/execution/recovery.md)
- [Contributing](CONTRIBUTING.md)
