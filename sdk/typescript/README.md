# TypeScript SDK

Worker-side client and runtime `ExecutionAdapter` for KasiTek Execution.

The package is `@kasitek/execution-client` (version `0.1.0`). The engine is
Rust; this package only talks to it over HTTP and makes the `@kasitek/runtime`
loop durable. It is published from this directory by the release workflow; from
a checkout, build it locally as below.

## Build and test

Prerequisites: Node 24 (the version CI uses), pnpm 10, and a Rust toolchain
when you want to run the integration test.

```bash
pnpm install --frozen-lockfile
pnpm build

# The durability test spawns the compiled server and writes a temporary SQLite file.
cargo build -p kasitek-execution-server   # from the repository root
pnpm test
```

`pnpm test` runs `node --test test/*.test.mjs`. The suite has five tests:

- the effect-key test checks that `effectIdempotencyKey` is stable across
  resumes and scoped per step;
- the durability test starts the compiled server, runs a scripted agent
  through the engine, crashes the worker after committed steps, resumes with
  the same `runId`, and asserts committed steps are not repeated;
- the signal/wait conformance test starts the compiled server and covers
  worker replacement after a suspend, duplicate `resolveWait` rejection, an old
  wait id failing to resolve a later wait, early signal queues resolved on wait
  registration, and late responses rejected after terminal state.
- the Gate G5 recovery test starts the compiled server and runtime durable
  adapter, commits a preference-writing tool step, crashes the worker, deletes
  the preference while down, and resumes: the committed step is replayed from
  the journal so the forgotten preference is not recreated.

The durability test needs `@kasitek/runtime` (or the sibling
`runtime/dist/index.js` path in this repository). Without it the test skips
rather than failing. `pnpm test` does not build the Rust server for you.

## Usage

Excerpt: the host supplies `agent`, `model`, and `runId`.

```ts
import { createAgentRuntime, ApprovalSuspensionSignal } from "@kasitek/runtime";
import { DurableExecutionAdapter, EngineClient } from "@kasitek/execution-client";

const client = new EngineClient({
  baseUrl: "http://127.0.0.1:8080",
  token: process.env.ENGINE_AUTH_TOKEN,
  tenantId: process.env.ENGINE_TENANT_ID ?? "default",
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
await client.complete(lease, result.output ?? {});
adapter.dispose();
```

## Replay and completion rules

- Each `executeStep` checks `GET /v1/executions/:id/steps/:key` first.
- A committed step returns its journaled output without calling the wrapped function.
- A missing step runs the function and commits the output under the same key.
- Resume the runtime with the **same `runId`**; operation IDs are derived from it.
- Approvals suspend the execution and throw the host-provided suspension error.
- `signal` while a matching wait is active resolves it; delivered before the
  wait is registered the payload is queued for a later wait of that name.
  `resolveWait` requires the exact current wait id and is not idempotent;
  duplicate or stale wait ids return a 4xx conflict. See
  `docs/architecture/concepts.md` ("Producer contract for wait responses") for
  the outbox rules for duplicate, early and late responses.
- `complete` and `fail` are not retried or made idempotent by this SDK. If the
  response is lost after the engine commits, query the execution instead of
  replaying the call.
- Steps are committed one HTTP request at a time. The SDK does not use the
  run-session lease, batch-commit or run-session completion routes.
- Heartbeats are sent on `heartbeatIntervalMs`; errors are ignored. A lost
  lease surfaces on the next mutating call, not as a local event.

For the effect window between provider success and step commit, see
[effect reconciliation](../../docs/operations/security.md#effect-reconciliation).
