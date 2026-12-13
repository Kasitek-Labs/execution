# KasiTek Execution

A durable execution engine for long-running workloads. Workers take time-bounded leases over HTTP, commit step results to a journal, and resume from committed steps after a crash. Workloads need not be AI agents.

It is written in Rust. One server process with SQLite is the default local setup; PostgreSQL backs production deployments that need concurrent writers or several server replicas.

## System architecture

```mermaid
flowchart TD
    accTitle: Who initiates each request?
    accDescr: The application submits work. A worker requests a lease and commits results through the server, but calls external providers directly.
    App("Application") -->|Submit work| Server("Execution server")
    Worker("Worker") -->|Lease work<br/>Commit results| Server
    Worker -->|Call directly| Provider("External provider")
    Server -->|Persist state and events| Store[("SQLite or PostgreSQL")]
    classDef default fill:#f6f8fa,stroke:#8494a7,color:#182838
    classDef primary fill:#164da2,stroke:#164da2,color:#fff
    class Server primary
```

## Run one durable job

The maintained quickstart runs one job against a single-node SQLite engine over HTTP: submit an execution, take a lease with a fencing token, commit a step to the journal, complete under that lease, and read the stored result back. You act as the worker with `curl`, so the lease and journal stay visible. No SDK, model key, or external service is involved.

**Prerequisites:** Rust 1.91 or newer with `cargo`, Bash, `curl` and `jq`, run from the `execution` directory of a checkout. The example binds to loopback, uses a disposable SQLite file and a synthetic execution ID, and removes only its own temporary directory.

**Start here:** [Run one durable job](examples/README.md) — the single maintained quickstart. It covers both terminals, expected output, the empty-lease response, an expired lease, the `409 CONFLICT` on a reused ID, and cleanup.

Excerpt (abridged) — the quickstart's final read-back:

```json
{
  "id": "demo-1755512345",
  "status": "completed",
  "result": {
    "done": true
  },
  "steps": [
    "model-1"
  ]
}
```

That output shows a committed journal step and a completed execution. The hello-world run does not exercise crash recovery, lease-expiry rejection, or provider deduplication. For the crash question, read [Crash recovery](docs/execution/recovery.md).

## What the engine provides

- **Leases with fencing tokens:** each lease carries an expiry and a fencing token. A write from an expired attempt is rejected with `LEASE_EXPIRED` or `STALE_ATTEMPT` instead of overwriting newer state.
- **Step journal and replay:** committed step output is persisted by key and returned on retry, so a resumed worker does not re-run a committed step.
- **Durable waits:** approvals, timers and external signals persist across worker crashes and server restarts.
- **Two stores:** SQLite for a single process; PostgreSQL when concurrent writers or multiple server replicas share one database.
- **Inspection:** the server serves a run inspector at `/ui`, and the `kasitek-execution` CLI reads the same SQLite database.
- **Clients:** the Rust crate `kasitek-execution-client` and the TypeScript package `@kasitek/execution-client`, plus an adapter for `@kasitek/runtime`.

Scope and limits: the engine guarantees that committed progress survives a restart and that a stale attempt cannot commit. It does not make an external side effect exactly-once. If a worker dies after a provider accepted a request but before the step commits, the retry can repeat that effect unless the provider or your application reconciles it. See [Crash recovery](docs/execution/recovery.md) for the commit boundary and the caller's obligations.

## Optional: a TypeScript agent worker

Once the HTTP job above has completed, you can drive the same engine from a TypeScript agent loop. This is an abridged excerpt from the [TypeScript SDK guide](sdk/typescript/README.md), not a standalone program: `model` and `agent` come from your `@kasitek/runtime` application, and `runId` is the leased execution ID. Install the package first with `pnpm install` in `sdk/typescript`.

```ts
import { createAgentRuntime, ApprovalSuspensionSignal } from "@kasitek/runtime";
import { DurableExecutionAdapter, EngineClient } from "@kasitek/execution-client";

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
const result = await runtime.run(agent, { runId: lease.execution_id, prompt: "Process order #1042" });
await client.complete(lease, result);
adapter.dispose();
```

The SDK guide explains how the adapter checks `/v1/executions/:id/steps/:key` before running a step, which keeps a resumed `runId` from repeating committed work.

## Stores and deployment

Start the server with `ENGINE_DB` for SQLite or `DATABASE_URL` for PostgreSQL (`DATABASE_URL` takes precedence). Setting `ENGINE_AUTH_TOKEN` enables bearer auth; API requests carry the configured tenant as `x-tenant-id` (`ENGINE_TENANT_ID`, default `default`). `ENGINE_ADDR` changes the listen address. For production shape, backups, limits and alerts, start at the [operations index](docs/operations/README.md).

## Related projects

Use the Execution Engine on its own or alongside these projects.

| Project | Description |
|---|---|
| [KasiTek Runtime](https://github.com/Kasitek-Labs/runtime) | Lightweight TypeScript runtime for building and running AI agents. |
| [KasiTek Agents](https://github.com/Kasitek-Labs/agents) | Self-hostable platform for deploying, managing, and operating AI agents. |
| [Evals](https://github.com/Kasitek-Labs/evals) | Evaluate agent behaviour, reliability, and performance. |

## Documentation

- [Documentation index](docs/README.md) — quickstart, architecture, crash recovery, operations, SDK and release history.
- [Changelog](CHANGELOG.md)
- [Security policy](SECURITY.md)

## Contributing

Contributions are welcome. See the [contributing guide](CONTRIBUTING.md) to get started.
