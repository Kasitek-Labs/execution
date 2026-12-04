# TypeScript SDK

Worker-side client and runtime `ExecutionAdapter` for `kasitek-execution-engine`.

The engine is Rust. This package only talks to it over HTTP and makes the
`kasitek-agent-runtime` loop durable.

## Build

```bash
pnpm install
pnpm build
pnpm test
```

`pnpm test` starts the compiled Rust server (`target/debug/kasitek-engine-server`),
runs a scripted agent through the engine, crashes the worker after a committed
tool step, resumes with the same `runId`, and proves the committed model/tool
steps are not repeated.

## Usage

```ts
import { createAgentRuntime, ApprovalSuspensionSignal } from "kasitek-agent-runtime";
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
  heartbeatIntervalMs: 10_000,
});

const runtime = createAgentRuntime({ model, executionAdapter: adapter });
const result = await runtime.run(agent, { runId, prompt: "go" });
await client.complete(lease, result);
adapter.dispose();
```

## Replay rules

- Each `executeStep` checks `GET /v1/executions/:id/steps/:key` first.
- A committed step returns its journaled output without calling the wrapped function.
- A missing step runs the function and commits the output under the same key.
- Resume the runtime with the **same `runId`**; operation IDs are derived from it.
- Approvals suspend the execution and throw the host-provided suspension error.
