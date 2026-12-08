# execution-engine

**Durable execution for work that must not be lost.**

`execution-engine` is a Rust engine for long-running, crash-safe workloads. A client submits a run. A worker leases it, executes steps, and journals each committed result. If the worker dies, another worker resumes from the journal instead of repeating committed work.

It is general-purpose — background jobs, payments, pipelines, agent workers — and ships with a first-class TypeScript SDK for making an [`agent-runtime`](https://github.com/iamenochchirima/agent-runtime) loop durable.

## Where it fits

```mermaid
flowchart TB
  subgraph Clients["Clients"]
    UI["Operator UI"]
    SDK["API clients / SDKs"]
    EV["evals"]
  end

  subgraph Server["agent-server"]
    API["REST + SSE API"]
    STATE["agents · sessions · runs"]
    OUTBOX["outbox / dispatcher"]
    WORKER["workers"]
  end

  subgraph Runtime["agent-runtime"]
    LOOP["agent loop"]
    CTX["context · policy · budgets"]
    PORTS["model · tool · MCP adapters"]
  end

  ENGINE["execution-engine<br/>leases · steps · journal"]
  MODELS["model providers"]
  TOOLS["tools · MCP · knowledge"]

  UI --> API
  SDK --> API
  EV -->|run + grade| API
  API --> STATE --> OUTBOX
  OUTBOX -->|inline / queue| WORKER
  OUTBOX -->|engine mode| ENGINE
  ENGINE -->|lease| WORKER
  WORKER --> LOOP --> CTX --> PORTS
  PORTS --> MODELS
  PORTS --> TOOLS

  classDef current fill:#fff3cd,stroke:#b8860b,stroke-width:2px
  class ENGINE current
```

In engine mode, `agent-server` submits the run. The engine leases it to an `agent-server` worker, and the worker runs the `agent-runtime` loop through the engine’s TypeScript SDK.

## Why it exists

- **Leases and fencing.** A run is owned by one worker at a time. Expired leases can be reclaimed safely.
- **A step journal, not a retry log.** Committed model and tool steps are replayed, never re-executed.
- **Waits are durable.** Approvals, timers, and external signals survive process restarts.
- **Two stores, one contract.** SQLite for local development; PostgreSQL for production and concurrency.
- **Per-tenant isolation.** Separate tenants, tokens, worker secrets, and optional payload encryption.
- **A real inspector.** Steps, events, attempts, state, children, failures, and deep links in one UI.

## How a run survives a crash

```mermaid
sequenceDiagram
  participant C as Client
  participant E as execution-engine
  participant W as Worker
  participant R as Runtime loop

  C->>E: submit run
  E-->>W: lease run
  W->>R: execute step 1
  R-->>W: result
  W->>E: commit step 1
  Note over W: worker crashes
  E-->>W: lease expires, run reclaimed
  E-->>W: lease to another worker
  W->>E: read committed steps
  E-->>W: step 1 already committed
  W->>R: resume at step 2
  R-->>W: result
  W->>E: commit step 2 + complete
  E-->>C: completed
```

## Quick start

Run the engine with SQLite:

```bash
ENGINE_ADDR=127.0.0.1:8080 \
ENGINE_DB=engine.sqlite \
ENGINE_AUTH_TOKEN=dev-token \
ENGINE_TENANT_ID=default \
cargo run -p engine-server
```

Submit and lease a run with the CLI:

```bash
cargo run -p engine-cli -- --db engine.sqlite submit \
  --id exec-1 --workload demo --input '{"hello":"world"}'

cargo run -p engine-cli -- --db engine.sqlite lease --worker cli-worker
```

Open the inspector at **http://127.0.0.1:8080/ui**. Use the token above and tenant `default`.

For PostgreSQL, set `DATABASE_URL`; it takes precedence over `ENGINE_DB`:

```bash
DATABASE_URL=postgres://user:pass@127.0.0.1:5432/engine \
ENGINE_AUTH_TOKEN=dev-token \
ENGINE_TENANT_ID=default \
ENGINE_WORKER_SECRET=worker-secret \
cargo run -p engine-server
```

## TypeScript SDK

The SDK is a worker-side HTTP client and `ExecutionAdapter`. It does not embed the Rust engine.

```ts
import { createAgentRuntime, ApprovalSuspensionSignal } from "@kasitek/agent-runtime";
import { DurableExecutionAdapter, EngineClient } from "@kasitek/execution-engine-client";

const client = new EngineClient({
  baseUrl: "http://127.0.0.1:8080",
  token: "dev-token",
  tenantId: "default",
});

const lease = await client.lease("worker-1", 30_000);
if (!lease) throw new Error("no work");

const adapter = new DurableExecutionAdapter({
  client,
  lease,
  suspension: (opId) => new ApprovalSuspensionSignal(opId),
});

const runtime = createAgentRuntime({ model, executionAdapter: adapter });
const result = await runtime.run(agent, { runId, prompt: "go" });
await client.complete(lease, result);
adapter.dispose();
```

See [`sdk/typescript`](sdk/typescript) for the full worker loop, replay rules, and tests.

## Stores and deployment

| Mode | Store | Use it for |
|---|---|---|
| Development | SQLite | Single process, fast local iteration |
| Production | PostgreSQL | Multiple workers, concurrency, operational backups |

The engine supports TLS, OTLP export, signed workers, tenant payload redaction/encryption, approval reminders, and backup/restore. See [operations](docs/operations/README.md) and [security](docs/operations/security.md).

## Repository map

| Crate / package | Responsibility |
|---|---|
| `engine-contracts` | Shared domain types and protocol contracts |
| `engine-core` | Run semantics, leases, steps, waits, events |
| `engine-store-sqlite` | SQLite persistence |
| `engine-store-postgres` | PostgreSQL persistence |
| `engine-server` | HTTP/worker API and run inspector |
| `engine-client` | Rust client |
| `engine-cli` | CLI binary `execution-engine`: submit, lease, inspect, operate |
| [`sdk/typescript`](sdk/typescript) | Worker client and `DurableExecutionAdapter` |

## Verification

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
./scripts/verify.sh
```

## Documentation

- [Concepts](docs/architecture/concepts.md)
- [Execution lifecycle](docs/execution/lifecycle.md)
- [Crash recovery](docs/execution/recovery.md)
- [Worker leases and fencing](docs/decisions/0003-worker-protocol-leases-fencing.md)
- [Run inspector](docs/decisions/0007-run-inspector-ui.md)
- [Backup and restore](docs/operations/backup-restore.md)
- [Security and limits](docs/operations/security.md)
- [Architecture decisions](docs/decisions/README.md)

- [Security policy](SECURITY.md)

## Related repositories

- [`agent-runtime`](https://github.com/iamenochchirima/agent-runtime) — worker-side TypeScript agent loop and `ExecutionAdapter`.
- [`agent-server`](https://github.com/iamenochchirima/agent-server) — API/worker control plane that dispatches runs to the engine.
- [`evals`](https://github.com/iamenochchirima/evals) — evaluation harness for measuring agent quality.
