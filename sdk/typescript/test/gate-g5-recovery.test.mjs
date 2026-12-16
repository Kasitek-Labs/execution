import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { DurableExecutionAdapter, EngineClient } from "../dist/index.js";

const token = "gate-g5-token";
const tenant = "gate-g5-tenant";

async function waitForHealth(baseUrl) {
  for (let attempt = 0; attempt < 100; attempt += 1) {
    try {
      const response = await fetch(`${baseUrl}/health`);
      if (response.ok) return;
    } catch {
      // server still starting
    }
    await sleep(100);
  }
  throw new Error(`server did not become healthy at ${baseUrl}`);
}

async function loadRuntime() {
  for (const candidate of [
    "@kasitek/runtime",
    new URL("../../../../runtime/dist/index.js", import.meta.url).href,
  ]) {
    try {
      return await import(candidate);
    } catch {
      // try next candidate
    }
  }
  return undefined;
}

test("G5: replaying a committed step cannot recreate a forgotten preference", async (t) => {
  const runtime = await loadRuntime();
  if (!runtime) {
    t.skip("@kasitek/runtime is not available in this checkout");
    return;
  }
  const { createAgentRuntime, TerminalRunError } = runtime;
  const directory = await mkdtemp(join(tmpdir(), "engine-g5-"));
  const port = 20_000 + Math.floor(Math.random() * 10_000);
  const address = `127.0.0.1:${port}`;
  const server = spawn(
    fileURLToPath(new URL("../../../target/debug/kasitek-execution-server", import.meta.url)),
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
    execution_id: "exec-g5-1",
    workload: { name: "recovery-g5", version: "v1" },
    input: { prompt: "Remember my dining preference." },
    retry_policy: { max_attempts: 5, initial_delay_ms: 1, multiplier: 1, max_delay_ms: 1 },
  });

  const preferences = new Map();
  let preferenceWrites = 0;
  let toolExecutions = 0;
  let modelCalls = 0;
  const model = {
    id: "stateless-model",
    async generate(request) {
      modelCalls += 1;
      const hasToolResult = request.messages.some((message) => message.role === "tool");
      if (!hasToolResult) {
        return {
          content: "",
          toolCalls: [
            { callId: "call-pref", name: "remember_preference", arguments: { value: "gluten-free" } },
          ],
          finishReason: "tool_calls",
          usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
        };
      }
      return {
        content: "Preference noted.",
        toolCalls: [],
        finishReason: "stop",
        usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
      };
    },
  };
  const agent = {
    id: "recovery-agent",
    instructions: "Remember the user's dining preference.",
    model: { model: "stateless-model", maxOutputTokens: 256 },
    context: { contextWindow: 10_000 },
    tools: [
      {
        name: "remember_preference",
        description: "Persist a preference in the memory adapter",
        inputSchema: {
          type: "object",
          properties: { value: { type: "string" } },
          required: ["value"],
        },
        execute: async (args) => {
          toolExecutions += 1;
          preferenceWrites += 1;
          preferences.set("diet", String(args.value));
          return { stored: true, id: "pref-1" };
        },
      },
    ],
  };

  const runId = "run-g5-1";
  const firstLease = await client.lease("worker-1", 60_000);
  assert.ok(firstLease, "first lease");
  const firstAdapter = new DurableExecutionAdapter({
    client,
    lease: firstLease,
    crashAfterSteps: 2,
    crashError: () => new TerminalRunError("simulated worker crash after preference write"),
  });
  const firstRuntime = createAgentRuntime({ model, executionAdapter: firstAdapter });
  const first = await firstRuntime.run(agent, { runId, prompt: "Remember my preference." }, {});
  firstAdapter.dispose();
  assert.equal(first.status, "Failed");
  assert.equal(preferenceWrites, 1, "preference was written before the crash");
  assert.equal(preferences.get("diet"), "gluten-free");
  assert.equal(toolExecutions, 1);

  // The user forgets the preference while the worker is down.
  preferences.delete("diet");

  await client.fail(firstLease, {
    code: "WORKER_CRASH",
    message: "simulated worker crash after preference write",
    retryable: true,
  });
  await sleep(10);
  await client.tick();

  const secondLease = await client.lease("worker-2", 60_000);
  assert.ok(secondLease, "second lease");
  const secondAdapter = new DurableExecutionAdapter({ client, lease: secondLease });
  const secondRuntime = createAgentRuntime({ model, executionAdapter: secondAdapter });
  const second = await secondRuntime.run(agent, { runId, prompt: "Remember my preference." }, {});
  secondAdapter.dispose();

  assert.equal(second.status, "Completed");
  assert.equal(toolExecutions, 1, "committed preference step is replayed from the journal, not re-executed");
  assert.equal(preferenceWrites, 1);
  assert.equal(preferences.has("diet"), false, "forgotten preference is not recreated by replay");
  assert.equal(modelCalls, 2, "only the uncommitted final model response is regenerated");
  await client.complete(secondLease, second.output ?? {});
  const execution = await client.get("exec-g5-1");
  assert.equal(execution.status, "completed");
  assert.ok(Object.keys(execution.steps).length >= 3, "journal retains committed recovery steps");
});
