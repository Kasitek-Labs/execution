# kasitek-execution-engine

An open-source, general-purpose durable execution engine written in Rust for distributed workloads, background jobs, payments, data pipelines, and AI agent workers.

> Design status: **proposed v0.1** — documentation baseline prior to initial implementation.

## Implementation

Current milestone: **Phase 0–2** — workspace, architecture decisions, pure execution state machine, durable step journal, in-memory store, deterministic simulation, SQLite store, and CLI.

- Linear: [KasiTek Execution Engine — V1 Implementation](https://linear.app/kasitek/project/kasitek-execution-engine-v1-implementation-08231f027ab2)
- Stash note: `e74a2d2f-2e27-4a06-8472-25f9bdacada9`
- Crates: `engine-contracts`, `engine-core`, `engine-store-sqlite`, `engine-store-postgres`, `engine-server`, `engine-client`, `engine-cli`
- The engine is Rust. The TypeScript SDK is a worker-side client and `ExecutionAdapter`, not the engine.

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

cargo run -p engine-cli -- --db engine.sqlite submit \
  --id exec-1 --workload agent --input '{"question":"hi"}'
cargo run -p engine-cli -- --db engine.sqlite lease --worker cli-worker
```


## Documentation

- [Documentation index](docs/README.md)
- [Offline architecture atlas](docs/atlas.html)
- [System context](docs/architecture/context.md)
- [Execution lifecycle](docs/execution/lifecycle.md)
- [Architecture decisions](docs/decisions/README.md)
- [Crash recovery](docs/execution/recovery.md)
- [Contributing](CONTRIBUTING.md)
