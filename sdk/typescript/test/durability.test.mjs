import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import {
  DurableExecutionAdapter,
  EngineClient,
} from "../dist/index.js";

const token = "e2e-token";
const tenant = "e2e-tenant";

test("runtime run survives a worker crash without repeating committed steps", async (t) => {
  const runtime = await loadRuntime();
  if (!runtime) {
    t.skip("kasitek-agent-runtime is not available in this checkout");
    return;
  }
  const { createAgentRuntime, TerminalRunError } = runtime;
  const directory = await mkdtemp(join(tmpdir(), "kasitek-engine-e2e-"));
  const port = 20_000 + Math.floor(Math.random() * 10_000);
  const address = `127.0.0.1:${port}`;
  const server = spawn(
    fileURLToPath(
      new URL("../../../target/debug/kasitek-engine-server", import.meta.url),
    ),
    [],
    {
      env: {
        ...process.env,
        ENGINE_ADDR: address,
        ENGINE_DB: join(directory, "engine.sqlite"),
        ENGINE_AUTH_TOKEN: token,
        ENGINE_TENANT_ID: tenant,
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  t.after(async () => {
    server.kill("SIGTERM");
    await rm(directory, { recursive: true, force: true });
  });

  await waitForHealth(`http://${address}`);
  const client = new EngineClient({
    baseUrl: `http://${address}`,
    token,
    tenantId: tenant,
  });

  await client.submit({
    execution_id: "exec-ts-1",
    workload: { name: "durable-agent", version: "v1" },
    input: { prompt: "go" },
    retry_policy: {
      max_attempts: 5,
      initial_delay_ms: 1,
      multiplier: 1,
      max_delay_ms: 1,
    },
  });

  const runId = "run-ts-1";
  let modelCalls = 0;
  let toolCalls = 0;
  const model = {
    id: "stateless-model",
    async generate(request) {
      modelCalls += 1;
      const hasToolResult = request.messages.some((message) => message.role === "tool");
      if (!hasToolResult) {
        return {
          content: "",
          toolCalls: [{ callId: "call-1", name: "echo", arguments: { value: 7 } }],
          finishReason: "tool_calls",
          usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
        };
      }
      return {
        content: "done",
        toolCalls: [],
        finishReason: "stop",
        usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
      };
    },
  };

  const agent = {
    id: "durable-agent",
    instructions: "Use the echo tool once, then answer.",
    model: { model: "stateless-model", maxOutputTokens: 256 },
    context: { contextWindow: 10_000 },
    tools: [
      {
        name: "echo",
        description: "Echo a value",
        inputSchema: {
          type: "object",
          properties: { value: { type: "number" } },
        },
        execute: async (args) => {
          toolCalls += 1;
          return { echo: args.value };
        },
      },
    ],
  };

  const firstLease = await client.lease("worker-1", 60_000);
  assert.ok(firstLease, "first lease");
  const firstAdapter = new DurableExecutionAdapter({
    client,
    lease: firstLease,
    crashAfterSteps: 2,
    crashError: () => new TerminalRunError("simulated worker crash"),
  });
  const firstRuntime = createAgentRuntime({
    model,
    executionAdapter: firstAdapter,
  });
  const first = await firstRuntime.run(
    agent,
    { runId, prompt: "go" },
    {},
  );
  firstAdapter.dispose();
  assert.equal(first.status, "Failed");

  await client.fail(firstLease, {
    code: "WORKER_CRASH",
    message: "simulated worker crash",
    retryable: true,
  });
  await sleep(10);
  await client.tick();

  const secondLease = await client.lease("worker-2", 60_000);
  assert.ok(secondLease, "second lease");
  const secondAdapter = new DurableExecutionAdapter({
    client,
    lease: secondLease,
  });
  const secondRuntime = createAgentRuntime({
    model,
    executionAdapter: secondAdapter,
  });
  const second = await secondRuntime.run(
    agent,
    { runId, prompt: "go" },
    {},
  );
  secondAdapter.dispose();

  assert.equal(second.status, "Completed");
  assert.equal(modelCalls, 2, "only the uncommitted model turn is called again");
  assert.equal(toolCalls, 1, "the committed tool step is not repeated");

  await client.complete(secondLease, second.output ?? {});
  const execution = await client.get("exec-ts-1");
  assert.equal(execution.status, "completed");
  assert.ok(Object.keys(execution.steps).length >= 3);
});

async function waitForHealth(baseUrl) {
  for (let attempt = 0; attempt < 100; attempt += 1) {
    try {
      const response = await fetch(`${baseUrl}/health`);
      if (response.ok) {
        return;
      }
    } catch {
      // server is still starting
    }
    await sleep(100);
  }
  throw new Error(`server did not become healthy at ${baseUrl}`);
}

async function loadRuntime() {
  for (const candidate of [
    "kasitek-agent-runtime",
    new URL("../../../../kasitek-agent-runtime/dist/index.js", import.meta.url)
      .href,
  ]) {
    try {
      return await import(candidate);
    } catch {
      // try the next candidate
    }
  }
  return undefined;
}
