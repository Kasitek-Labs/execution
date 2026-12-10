import type {
  Budget,
  Execution,
  JsonValue,
  Lease,
  ProtocolInfo,
  StepRecord,
  SubmitExecution,
  SuspendOutcome,
  WaitKind,
  WaitResolution,
  WorkerRegistration,
} from "./types.js";

/** Protocol version this SDK negotiates with the server. */
export const PROTOCOL_VERSION = 1;

export interface EngineClientOptions {
  baseUrl: string;
  token?: string;
  tenantId?: string;
  workerSecret?: string;
  fetchImpl?: typeof fetch;
}

export class EngineApiError extends Error {
  constructor(
    readonly status: number,
    readonly body: string,
  ) {
    super(`engine API ${status}: ${body}`);
    this.name = "EngineApiError";
  }
}

export class EngineClient {
  private readonly baseUrl: string;
  private readonly token?: string;
  private readonly tenantId: string;
  private readonly workerSecret?: string;
  private readonly fetchImpl: typeof fetch;

  constructor(options: EngineClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/$/, "");
    this.token = options.token;
    this.tenantId = options.tenantId ?? "default";
    this.workerSecret = options.workerSecret;
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
  }

  withWorkerSecret(secret: string): EngineClient {
    return new EngineClient({
      baseUrl: this.baseUrl,
      token: this.token,
      tenantId: this.tenantId,
      workerSecret: secret,
      fetchImpl: this.fetchImpl,
    });
  }

  /** Fetch the server's protocol advertisement (`GET /v1/protocol`). */
  async protocol(): Promise<ProtocolInfo> {
    return this.getJson<ProtocolInfo>("/v1/protocol");
  }

  /** Register a worker, negotiating the protocol version first. */
  async registerWorker(
    workerId: string,
    capabilities: string[] = [],
  ): Promise<WorkerRegistration> {
    return this.postWorker<WorkerRegistration>(
      "/v1/worker/register",
      { worker_id: workerId, capabilities, protocol_version: PROTOCOL_VERSION },
      workerId,
    );
  }

  async submit(command: SubmitExecution): Promise<Execution> {
    return this.post("/v1/executions", command);
  }

  async get(id: string): Promise<Execution> {
    return this.getJson(`/v1/executions/${encodeURIComponent(id)}`);
  }

  async getStep(id: string, key: string): Promise<StepRecord | null> {
    return this.getJson(
      `/v1/executions/${encodeURIComponent(id)}/steps/${encodeURIComponent(key)}`,
    );
  }

  async list(): Promise<Execution[]> {
    return this.getJson("/v1/executions");
  }

  async cancel(id: string, reason: string): Promise<Execution> {
    return this.post(`/v1/executions/${encodeURIComponent(id)}/cancel`, { reason });
  }

  async pause(id: string): Promise<Execution> {
    return this.post(`/v1/executions/${encodeURIComponent(id)}/pause`, {});
  }

  async resume(id: string): Promise<Execution> {
    return this.post(`/v1/executions/${encodeURIComponent(id)}/resume`, {});
  }

  /** Operator retry of a terminally failed execution (committed steps replay). */
  async retry(id: string): Promise<Execution> {
    return this.post(`/v1/executions/${encodeURIComponent(id)}/retry`, {});
  }

  /** Permanently purge a terminal execution and its journal. */
  async purge(id: string): Promise<void> {
    const response = await this.fetchImpl(
      `${this.baseUrl}/v1/executions/${encodeURIComponent(id)}`,
      { method: "DELETE", headers: this.headers() },
    );
    if (!response.ok) {
      throw new EngineApiError(response.status, await response.text());
    }
  }

  async signal(id: string, name: string, payload: JsonValue): Promise<Execution> {
    return this.post(`/v1/executions/${encodeURIComponent(id)}/signals`, {
      name,
      payload,
    });
  }

  async resolveWait(
    id: string,
    waitId: string,
    resolution: WaitResolution,
  ): Promise<Execution> {
    return this.post(
      `/v1/executions/${encodeURIComponent(id)}/waits/${encodeURIComponent(waitId)}/resolve`,
      resolution,
    );
  }

  async events(id: string): Promise<unknown[]> {
    return this.eventsAfter(id, 0);
  }

  async eventsAfter(id: string, after: number): Promise<unknown[]> {
    const response = await this.fetchImpl(
      `${this.baseUrl}/v1/executions/${encodeURIComponent(id)}/events?after=${after}`,
      { headers: this.headers("text/event-stream") },
    );
    if (!response.ok) {
      throw new EngineApiError(response.status, await response.text());
    }
    const text = await response.text();
    const events: unknown[] = [];
    for (const line of text.split("\n")) {
      const data = line.startsWith("data:") ? line.slice(5).trim() : "";
      if (data) {
        events.push(JSON.parse(data) as unknown);
      }
    }
    return events;
  }

  async lease(workerId: string, leaseMs: number): Promise<Lease | null> {
    return this.postWorker(
      "/v1/worker/lease",
      { worker_id: workerId, lease_ms: leaseMs },
      workerId,
    );
  }

  async heartbeat(lease: Lease, leaseMs: number): Promise<Lease> {
    return this.postWorker(
      "/v1/worker/heartbeat",
      { lease, lease_ms: leaseMs },
      lease.worker_id,
    );
  }

  async commitStep(
    lease: Lease,
    key: string,
    kind: string,
    input: JsonValue,
    output: JsonValue,
  ): Promise<StepRecord> {
    return this.postWorker(
      "/v1/worker/steps",
      { lease, key, kind, input, output },
      lease.worker_id,
    );
  }

  async complete(lease: Lease, output: JsonValue): Promise<Execution> {
    return this.postWorker(
      "/v1/worker/complete",
      { lease, output },
      lease.worker_id,
    );
  }

  async fail(
    lease: Lease,
    error: { code: string; message: string; retryable: boolean; details?: JsonValue },
  ): Promise<Execution> {
    return this.postWorker(
      "/v1/worker/fail",
      { lease, error },
      lease.worker_id,
    );
  }

  async suspend(
    lease: Lease,
    opId: string,
    wait: WaitKind,
  ): Promise<SuspendOutcome> {
    return this.postWorker(
      "/v1/worker/suspend",
      { lease, op_id: opId, wait },
      lease.worker_id,
    );
  }

  async tick(): Promise<unknown[]> {
    return this.post("/v1/admin/tick", {});
  }

  async submitChild(parentId: string, command: SubmitExecution): Promise<Execution> {
    return this.post(
      `/v1/executions/${encodeURIComponent(parentId)}/children`,
      command,
    );
  }

  async children(parentId: string): Promise<Execution[]> {
    return this.getJson(
      `/v1/executions/${encodeURIComponent(parentId)}/children`,
    );
  }

  async setBudget(id: string, budget: Budget): Promise<Execution> {
    return this.post(`/v1/executions/${encodeURIComponent(id)}/budget`, budget);
  }

  async getState(id: string): Promise<Record<string, JsonValue>> {
    return this.getJson(`/v1/executions/${encodeURIComponent(id)}/state`);
  }

  async setState(
    lease: Lease,
    key: string,
    value: JsonValue,
  ): Promise<Execution> {
    return this.postWorker(
      "/v1/worker/state",
      { lease, key, value },
      lease.worker_id,
    );
  }

  async deleteState(lease: Lease, key: string): Promise<Execution> {
    return this.postWorker(
      "/v1/worker/state/delete",
      { lease, key },
      lease.worker_id,
    );
  }

  async charge(
    lease: Lease,
    tokens: number,
    costMicros: number,
  ): Promise<Execution> {
    return this.postWorker(
      "/v1/worker/usage",
      { lease, tokens, cost_micros: costMicros },
      lease.worker_id,
    );
  }

  private async getJson<T>(path: string): Promise<T> {
    const response = await this.fetchImpl(`${this.baseUrl}${path}`, {
      headers: this.headers(),
    });
    return this.parse<T>(response);
  }

  private async postWorker<T>(
    path: string,
    body: unknown,
    workerId: string,
  ): Promise<T> {
    const headers = this.headers("application/json", "application/json");
    if (this.workerSecret) {
      const timestamp = Date.now();
      const canonical = `${timestamp}\nPOST\n${path}\n${workerId}`;
      const signature = await hmacHex(this.workerSecret, canonical);
      headers.set("x-worker-id", workerId);
      headers.set("x-worker-timestamp", String(timestamp));
      headers.set("x-worker-signature", signature);
    }
    const response = await this.fetchImpl(`${this.baseUrl}${path}`, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
    });
    return this.parse<T>(response);
  }

  private async post<T>(path: string, body: unknown): Promise<T> {
    const response = await this.fetchImpl(`${this.baseUrl}${path}`, {
      method: "POST",
      headers: this.headers("application/json", "application/json"),
      body: JSON.stringify(body),
    });
    return this.parse<T>(response);
  }

  private headers(accept?: string, contentType?: string): Headers {
    const headers = new Headers();
    headers.set("x-tenant-id", this.tenantId);
    if (this.token) {
      headers.set("authorization", `Bearer ${this.token}`);
    }
    if (accept) {
      headers.set("accept", accept);
    }
    if (contentType) {
      headers.set("content-type", contentType);
    }
    return headers;
  }

  private async parse<T>(response: Response): Promise<T> {
    if (!response.ok) {
      throw new EngineApiError(response.status, await response.text());
    }
    return (await response.json()) as T;
  }
}

async function hmacHex(secret: string, message: string): Promise<string> {
  const encoder = new TextEncoder();
  const key = await crypto.subtle.importKey(
    "raw",
    encoder.encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const signature = await crypto.subtle.sign("HMAC", key, encoder.encode(message));
  return [...new Uint8Array(signature)]
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}
