import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { EngineApiError, EngineClient } from "../dist/index.js";

const token = "signal-wait-token";
const tenant = "signal-wait-tenant";

const serverBinary = fileURLToPath(
  new URL("../../../target/debug/kasitek-execution-server", import.meta.url),
);

function waitingWait(outcome) {
  const wait = outcome?.Waiting ?? outcome?.waiting;
  if (!wait?.id) {
    throw new Error(`expected Waiting outcome, got ${JSON.stringify(outcome)}`);
  }
  return wait;
}

function resolvedOutcome(outcome) {
  const resolved = outcome?.Resolved ?? outcome?.resolved;
  if (!resolved?.wait?.id) {
    throw new Error(`expected Resolved outcome, got ${JSON.stringify(outcome)}`);
  }
  return resolved;
}

async function waitForHealth(baseUrl) {
  for (let attempt = 0; attempt < 100; attempt += 1) {
    try {
      const response = await fetch(`${baseUrl}/health`);
      if (response.ok) return;
    } catch {
      // server is still starting
    }
    await sleep(100);
  }
  throw new Error(`server did not become healthy at ${baseUrl}`);
}

async function startEngine(t) {
  const directory = await mkdtemp(join(tmpdir(), "engine-signal-wait-"));
  const port = 20_000 + Math.floor(Math.random() * 10_000);
  const address = `127.0.0.1:${port}`;
  const server = spawn(serverBinary, [], {
    env: {
      ...process.env,
      ENGINE_ADDR: address,
      ENGINE_DB: join(directory, "engine.sqlite"),
      ENGINE_AUTH_TOKEN: token,
      ENGINE_TENANT_ID: tenant,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  t.after(async () => {
    server.kill("SIGTERM");
    await rm(directory, { recursive: true, force: true });
  });
  await waitForHealth(`http://${address}`);
  return new EngineClient({
    baseUrl: `http://${address}`,
    token,
    tenantId: tenant,
  });
}

async function submitJob(client, id, name = "workflow-step") {
  return client.submit({
    execution_id: id,
    workload: { name, version: "v1" },
    input: { caseId: id },
    retry_policy: { max_attempts: 3, initial_delay_ms: 1, multiplier: 1, max_delay_ms: 1 },
  });
}

test("wait resolution resumes once after worker replacement and rejects duplicates and stale wait ids", async (t) => {
  const client = await startEngine(t);
  await submitJob(client, "wait-conf-1");

  const lease1 = await client.lease("worker-1", 60_000);
  assert.ok(lease1, "first worker lease");
  await client.commitStep(
    lease1,
    "interpret",
    "agent",
    { runId: "wait-conf-1", turn: 0 },
    { date: "2026-01-05", zone: "A", region: "EU" },
  );
  const suspended = await client.suspend(lease1, "approval-slot", {
    kind: "approval",
    request: { tool: "book", slot: "2026-01-05T10:00" },
    reminder_at: null,
  });
  const wait1 = waitingWait(suspended);
  assert.equal(wait1.op_id, "approval-slot");
  assert.equal((await client.get("wait-conf-1")).status, "waiting");
  assert.equal(await client.lease("worker-2", 60_000), null, "no lease while waiting");

  const eventsBeforeResolve = await client.events("wait-conf-1");
  const resolved = await client.resolveWait("wait-conf-1", wait1.id, {
    resolution: "approved",
    data: { approved: true, by: "supervisor" },
  });
  assert.equal(resolved.status, "ready");
  assert.ok(resolved.steps["approval-slot"], "approval wait committed a step");
  const eventsAfterResolve = await client.events("wait-conf-1");
  assert.ok(eventsAfterResolve.length > eventsBeforeResolve.length);

  // Duplicate delivery is a conflict, not an idempotent success and not a second step.
  await assert.rejects(
    client.resolveWait("wait-conf-1", wait1.id, {
      resolution: "approved",
      data: { approved: true, by: "supervisor" },
    }),
    (error) => error instanceof EngineApiError && error.status >= 400 && error.status < 500,
  );
  const afterDuplicate = await client.get("wait-conf-1");
  assert.deepEqual(Object.keys(afterDuplicate.steps).sort(), ["approval-slot", "interpret"]);
  assert.equal(
    (await client.events("wait-conf-1")).length,
    eventsAfterResolve.length,
    "failed duplicate delivery emits no journal event",
  );

  // Worker replacement resumes from the journal without recommitting completed steps.
  const lease2 = await client.lease("worker-2", 60_000);
  assert.ok(lease2, "second worker lease after resolution");
  const existingInterpret = await client.getStep("wait-conf-1", "interpret");
  assert.deepEqual(existingInterpret.output, {
    date: "2026-01-05",
    zone: "A",
    region: "EU",
  });
  const existingApproval = await client.getStep("wait-conf-1", "approval-slot");
  assert.equal(existingApproval.kind, "wait");
  await client.commitStep(
    lease2,
    "book",
    "tool",
    { slot: "2026-01-05T10:00" },
    { jobId: "job-1" },
  );
  const completed = await client.complete(lease2, { jobId: "job-1" });
  assert.equal(completed.status, "completed");
  assert.deepEqual(Object.keys(completed.steps).sort(), ["approval-slot", "book", "interpret"]);
  assert.equal(Object.keys(completed.steps).length, 3);

  // An old wait identifier cannot resolve a later wait on another execution.
  await submitJob(client, "wait-conf-2");
  const leaseA = await client.lease("worker-3", 60_000);
  assert.ok(leaseA);
  const waitA = waitingWait(
    await client.suspend(leaseA, "wait-a", { kind: "signal", name: "first" }),
  );
  await client.resolveWait("wait-conf-2", waitA.id, {
    resolution: "signal",
    name: "first",
    payload: { response: 1 },
  });
  const leaseB = await client.lease("worker-4", 60_000);
  assert.ok(leaseB);
  await client.commitStep(leaseB, "between", "tool", {}, { between: true });
  const waitB = waitingWait(
    await client.suspend(leaseB, "wait-b", { kind: "signal", name: "second" }),
  );
  assert.notEqual(waitB.id, waitA.id);
  await assert.rejects(
    client.resolveWait("wait-conf-2", waitA.id, {
      resolution: "signal",
      name: "first",
      payload: { response: "stale-retry" },
    }),
    (error) => error instanceof EngineApiError && error.status >= 400 && error.status < 500,
  );
  const stillWaiting = await client.get("wait-conf-2");
  assert.equal(stillWaiting.status, "waiting");
  assert.equal(stillWaiting.steps["wait-b"], undefined, "stale wait id must not commit the later wait step");
  assert.equal((await client.getStep("wait-conf-2", "wait-a")).output.payload.response, 1);

  await client.signal("wait-conf-2", "second", { response: 2 });
  const afterSignal = await client.get("wait-conf-2");
  const waitStep = afterSignal.steps["wait-b"];
  assert.ok(waitStep, "current wait resolved by signal");
  assert.equal(waitStep.output.payload.response, 2);
  const leaseC = await client.lease("worker-5", 60_000);
  assert.ok(leaseC);
  const completedSecond = await client.complete(leaseC, { response: 2 });
  assert.equal(completedSecond.status, "completed");
  assert.deepEqual(Object.keys(completedSecond.steps).sort(), ["between", "wait-a", "wait-b"]);
});

test("early signals resolve on registration and late responses are rejected after terminal state", async (t) => {
  const client = await startEngine(t);
  await submitJob(client, "early-conf-1");
  const lease = await client.lease("worker-1", 60_000);
  assert.ok(lease);
  // Early response: signal arrives while the worker is still running.
  const earlyPayload = { slot: "s-1", source: "customer" };
  const signalled = await client.signal("early-conf-1", "slot-chosen", earlyPayload);
  assert.equal(signalled.status, "running");
  const suspended = await client.suspend(lease, "wait-slot", {
    kind: "signal",
    name: "slot-chosen",
  });
  const resolved = resolvedOutcome(suspended);
  assert.equal(resolved.wait.op_id, "wait-slot");
  assert.equal(resolved.step.kind, "wait");
  assert.deepEqual(resolved.step.output.payload, earlyPayload);
  const afterSuspend = await client.get("early-conf-1");
  assert.equal(afterSuspend.status, "ready");
  assert.deepEqual(afterSuspend.steps["wait-slot"].output.payload, earlyPayload);

  const lease2 = await client.lease("worker-2", 60_000);
  assert.ok(lease2);
  const completed = await client.complete(lease2, { slot: "s-1" });
  assert.equal(completed.status, "completed");

  // Late wait resolution and late signals are rejected after completion.
  await assert.rejects(
    client.resolveWait("early-conf-1", resolved.wait.id, {
      resolution: "signal",
      name: "slot-chosen",
      payload: { slot: "s-late" },
    }),
    (error) => error instanceof EngineApiError && error.status >= 400 && error.status < 500,
  );
  await assert.rejects(
    client.signal("early-conf-1", "slot-chosen", { slot: "s-late" }),
    (error) => error instanceof EngineApiError && error.status >= 400 && error.status < 500,
  );
  const final = await client.get("early-conf-1");
  assert.equal(final.status, "completed");
  assert.deepEqual(Object.keys(final.steps), ["wait-slot"]);
  assert.deepEqual(final.steps["wait-slot"].output.payload, earlyPayload);
});
