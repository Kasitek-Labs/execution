# kasitek-execution-engine

An open-source, general-purpose durable execution engine written in Rust for distributed workloads, background jobs, payments, data pipelines, and AI agent workers.

> Design status: **proposed v0.1** — documentation baseline prior to initial implementation.

## Implementation

Current milestone: **Phase 0–8** — workspace, architecture decisions, pure execution state machine, durable step journal, deterministic simulation, SQLite + PostgreSQL stores, CLI, HTTP server/worker protocol, Rust client, TypeScript SDK/runtime adapter, run inspector UI, workload contracts/deploy impact, execution trees, keyed state, budgets/usage, and resumable event streams.

- Linear: [KasiTek Execution Engine — V1 Implementation](https://linear.app/kasitek/project/kasitek-execution-engine-v1-implementation-08231f027ab2)
- Stash note: `e74a2d2f-2e27-4a06-8472-25f9bdacada9`
- Crates: `engine-contracts`, `engine-core`, `engine-store-sqlite`, `engine-store-postgres`, `engine-server`, `engine-client`, `engine-cli`
- TypeScript SDK: [`sdk/typescript`](sdk/typescript) — client and `DurableExecutionAdapter`
- Run inspector: `http://127.0.0.1:8080/ui` (served by `engine-server`; read-only until controls are enabled)
- The engine is Rust. The TypeScript SDK is a worker-side client and `ExecutionAdapter`, not the engine.

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

cargo run -p engine-cli -- --db engine.sqlite submit \
  --id exec-1 --workload agent --input '{"question":"hi"}'
cargo run -p engine-cli -- --db engine.sqlite lease --worker cli-worker

ENGINE_ADDR=127.0.0.1:8080 ENGINE_DB=engine.sqlite \
  ENGINE_AUTH_TOKEN=dev-token ENGINE_TENANT_ID=default \
  cargo run -p engine-server

# PostgreSQL (takes precedence over ENGINE_DB)
DATABASE_URL=postgres://user:pass@127.0.0.1:5432/engine \
  ENGINE_AUTH_TOKEN=dev-token ENGINE_TENANT_ID=default \
  cargo run -p engine-server

# PostgreSQL conformance tests
TEST_DATABASE_URL=postgres://postgres@127.0.0.1:55440/engine_test \
  cargo test -p engine-store-postgres --test postgres -- --ignored

cd sdk/typescript && pnpm install && pnpm build && pnpm test
```




## Documentation

- [Documentation index](docs/README.md)
- [Offline architecture atlas](docs/atlas.html)
- [System context](docs/architecture/context.md)
- [Execution lifecycle](docs/execution/lifecycle.md)
- [Architecture decisions](docs/decisions/README.md)
- [Crash recovery](docs/execution/recovery.md)
- [Contributing](CONTRIBUTING.md)
