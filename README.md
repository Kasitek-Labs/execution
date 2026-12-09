# KasiTek Execution

A durable, open-source execution engine for long-running workloads.

The engine accepts runs, leases them to workers, records committed steps in a journal, and resumes from the journal after crashes or restarts. It is written in Rust, supports SQLite for local development and PostgreSQL for production, and can run general-purpose workloads as well as AI agents.

## Features

- **Leased execution with fencing:** Workers hold time-bounded leases with fencing tokens so expired attempts cannot overwrite state.
- **Step journal & replay:** Committed step results are persisted and replayed on recovery instead of being re-executed.
- **Durable waits:** Approvals, timers, and external signals survive worker crashes and process restarts.
- **SQLite & PostgreSQL:** Use SQLite for single-process local development and PostgreSQL for concurrent production workloads.
- **Tenant isolation & security:** Separate tenants, scoped tokens, signed workers, and optional payload redaction and encryption.
- **Run inspector:** Built-in web UI and CLI to inspect steps, events, attempts, state, child runs, and failures.
- **Rust & TypeScript SDKs:** Integrate workers from Rust or TypeScript, including a `DurableExecutionAdapter` for the Agent Runtime.

## Example

Attach a TypeScript worker to the engine and run a durable agent loop.

```typescript
import { ApprovalSuspensionSignal, createAgentRuntime } from "@kasitek/runtime";
import { DurableExecutionAdapter, EngineClient } from "@kasitek/execution-client";

const client = new EngineClient({
  baseUrl: "http://127.0.0.1:8080",
  token: "dev-token",
  tenantId: "default",
});

const lease = await client.lease("worker-1", 30_000);
if (!lease) throw new Error("No work available");

const adapter = new DurableExecutionAdapter({
  client,
  lease,
  suspension: (opId) => new ApprovalSuspensionSignal(opId),
});

const runtime = createAgentRuntime({ model, executionAdapter: adapter });
const result = await runtime.run(agent, { runId: lease.execution_id, prompt: "Process order #1042" });

await client.complete(lease, result);
adapter.dispose();
```

See [`sdk/typescript`](sdk/typescript) for the full worker loop, replay rules, and tests.

## Getting started

Requires Rust (`cargo`). Start the engine locally with SQLite:

```bash
ENGINE_ADDR=127.0.0.1:8080 \
ENGINE_DB=engine.sqlite \
ENGINE_AUTH_TOKEN=dev-token \
ENGINE_TENANT_ID=default \
cargo run -p kasitek-execution-server
```

Submit and lease a run with the CLI:

```bash
cargo run -p kasitek-execution-cli -- --db engine.sqlite submit \
  --id exec-1 --workload demo --input '{"hello":"world"}'

cargo run -p kasitek-execution-cli -- --db engine.sqlite lease --worker cli-worker
```

Open the run inspector at `http://127.0.0.1:8080/ui` using the token above and tenant `default`. For PostgreSQL, set `DATABASE_URL` instead of `ENGINE_DB`.

## Related projects

Use the Execution Engine on its own or alongside these projects.

| Project | Description |
|---|---|
| [KasiTek Runtime](https://github.com/Kasitek-Labs/runtime) | Lightweight TypeScript runtime for building and running AI agents. |
| [KasiTek Agents](https://github.com/Kasitek-Labs/agents) | Self-hostable platform for deploying, managing, and operating AI agents. |
| [Evals](https://github.com/Kasitek-Labs/evals) | Evaluate agent behaviour, reliability, and performance. |

## Documentation

- [Documentation](docs/README.md) — architecture, crash recovery, operations, security, and backup guides.
- [Security policy](SECURITY.md)

## Contributing

Contributions are welcome. See the [contributing guide](CONTRIBUTING.md) to get started.
