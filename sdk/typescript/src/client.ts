import type {
  Budget,
  Execution,
  JsonValue,
  Lease,
  StepRecord,
  SubmitExecution,
  SuspendOutcome,
  WaitKind,
  WaitResolution,
} from "./types.js";

export interface EngineClientOptions {
  baseUrl: string;
  token?: string;
  tenantId?: string;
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
  private readonly fetchImpl: typeof fetch;

  constructor(options: EngineClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/$/, "");
    this.token = options.token;
    this.tenantId = options.tenantId ?? "default";
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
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
    return this.post("/v1/worker/lease", {
      worker_id: workerId,
      lease_ms: leaseMs,
    });
  }

  async heartbeat(lease: Lease, leaseMs: number): Promise<Lease> {
    return this.post("/v1/worker/heartbeat", { lease, lease_ms: leaseMs });
  }

  async commitStep(
    lease: Lease,
    key: string,
    kind: string,
    input: JsonValue,
    output: JsonValue,
  ): Promise<StepRecord> {
    return this.post("/v1/worker/steps", { lease, key, kind, input, output });
  }

  async complete(lease: Lease, output: JsonValue): Promise<Execution> {
    return this.post("/v1/worker/complete", { lease, output });
  }

  async fail(
    lease: Lease,
    error: { code: string; message: string; retryable: boolean; details?: JsonValue },
  ): Promise<Execution> {
    return this.post("/v1/worker/fail", { lease, error });
  }

  async suspend(
    lease: Lease,
    opId: string,
    wait: WaitKind,
  ): Promise<SuspendOutcome> {
    return this.post("/v1/worker/suspend", { lease, op_id: opId, wait });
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
    return this.post("/v1/worker/state", { lease, key, value });
  }

  async deleteState(lease: Lease, key: string): Promise<Execution> {
    return this.post("/v1/worker/state/delete", { lease, key });
  }

  async charge(
    lease: Lease,
    tokens: number,
    costMicros: number,
  ): Promise<Execution> {
    return this.post("/v1/worker/usage", {
      lease,
      tokens,
      cost_micros: costMicros,
    });
  }

  private async getJson<T>(path: string): Promise<T> {
    const response = await this.fetchImpl(`${this.baseUrl}${path}`, {
      headers: this.headers(),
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
