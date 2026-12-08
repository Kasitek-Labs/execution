# execution-engine

An open-source, general-purpose durable execution engine written in Rust for distributed workloads, background jobs, payments, data pipelines, and AI agent workers.

> Design status: **proposed v0.1** — documentation baseline prior to initial implementation.

> Repository: [`iamenochchirima/execution-engine`](https://github.com/iamenochchirima/execution-engine). Crate, binary, and SDK package names are unchanged by the repository rename.

## Implementation

Current milestone: **Phase 0–9** — the full V1 implementation plan plus hardening: core semantics, SQLite + PostgreSQL stores, CLI, HTTP/worker protocol, Rust/TypeScript clients, run inspector, workload contracts/deploy impact, execution trees/state/budgets, signed workers, tenant payload redaction/encryption, TLS, OTel export, and approval reminders.

- Linear: [KasiTek Execution Engine — V1 Implementation](https://linear.app/kasitek/project/kasitek-execution-engine-v1-implementation-08231f027ab2)
- Stash note: `e74a2d2f-2e27-4a06-8472-25f9bdacada9`
- Crates: `engine-contracts`, `engine-core`, `engine-store-sqlite`, `engine-store-postgres`, `engine-server`, `engine-client`, `engine-cli`
- TypeScript SDK: [`sdk/typescript`](sdk/typescript) — client and `DurableExecutionAdapter`
- Run inspector: `http://127.0.0.1:8080/ui` (served by `engine-server`; read-only until controls are enabled)
- Operations: [backup/restore](docs/operations/backup-restore.md), [security and limits](docs/operations/security.md)
- The engine is Rust. The TypeScript SDK is a worker-side client and `ExecutionAdapter`, not the engine.
- Worker model: engine leases/invokes a **run**, the runtime loop executes in-process and journals steps through an SDK journal context; per-step HTTP is a debug surface, not the target. Conversation/session state stays in Agent Server. See [ADR 0012](docs/decisions/0012-run-invocation-and-ownership.md).

## Related repositories

- [`agent-runtime`](https://github.com/iamenochchirima/agent-runtime) — worker-side TypeScript agent loop and `ExecutionAdapter`.
- [`agent-server`](https://github.com/iamenochchirima/agent-server) — API/worker server that dispatches runs to the engine.
- [`evals`](https://github.com/iamenochchirima/evals) — standalone evaluation harness for agents.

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
  ENGINE_WORKER_SECRET=worker-secret \
  ENGINE_TENANT_KEY=00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff \
  cargo run -p engine-server

# TLS and OTLP export
ENGINE_TLS_CERT=/path/cert.pem ENGINE_TLS_KEY=/path/key.pem \
  OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 \
  cargo run -p engine-server

# PostgreSQL conformance tests
TEST_DATABASE_URL=postgres://postgres@127.0.0.1:55440/engine_test \
  cargo test -p engine-store-postgres --test postgres -- --ignored

cd sdk/typescript && pnpm install && pnpm build && pnpm test
```

Run the full verification pipeline:

```bash
./scripts/verify.sh
```





## Documentation

- [Documentation index](docs/README.md)
- [Offline architecture atlas](docs/atlas.html)
- [System context](docs/architecture/context.md)
- [Execution lifecycle](docs/execution/lifecycle.md)
- [Architecture decisions](docs/decisions/README.md)
- [Crash recovery](docs/execution/recovery.md)
- [Contributing](CONTRIBUTING.md)
