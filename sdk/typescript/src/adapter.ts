import type { EngineClient } from "./client.js";
import type {
  ApprovalDecision,
  ApprovalRequest,
  ExecutionAdapter,
  ExecutionStepContext,
  JsonValue,
  Lease,
} from "./types.js";

export class SyntheticCrashError extends Error {
  constructor(readonly committedSteps: number) {
    super(`simulated worker crash after ${committedSteps} committed step(s)`);
    this.name = "SyntheticCrashError";
  }
}

export interface DurableExecutionAdapterOptions {
  client: EngineClient;
  lease: Lease;
  /** Host-provided suspension error, e.g. the runtime's ApprovalSuspensionSignal. */
  suspension?: (opId: string) => Error;
  heartbeatIntervalMs?: number;
  /** Test hook: throw after this many newly committed steps. Replayed steps do not count. */
  crashAfterSteps?: number;
  /** Error thrown when `crashAfterSteps` fires. Defaults to SyntheticCrashError. */
  crashError?: () => Error;
}

/**
 * Stable idempotency key for an external effect executed inside a step.
 *
 * Derived only from the execution id and the deterministic step op id, so
 * it is identical on every resume/retry of the same step. Pass it to
 * providers that accept idempotency keys: if a worker crashes after the
 * provider applied the effect but before the step commit landed, the
 * re-execution presents the same key and the provider can dedupe instead
 * of applying the effect twice. See docs/operations/security.md
 * ("Effect reconciliation").
 */
export function effectIdempotencyKey(executionId: string, opId: string): string {
  return `${executionId}:${opId}`;
}

/**
 * Execution adapter that makes a runtime run durable through the engine's step
 * journal. Replayed steps are returned from the journal without invoking the
 * wrapped model/tool function.
 */
export class DurableExecutionAdapter implements ExecutionAdapter {
  readonly id = "engine";
  private committedSteps = 0;
  private heartbeatTimer?: ReturnType<typeof setInterval>;

  constructor(private readonly options: DurableExecutionAdapterOptions) {
    if (options.heartbeatIntervalMs && options.heartbeatIntervalMs > 0) {
      this.heartbeatTimer = setInterval(() => {
        void this.options.client
          .heartbeat(this.options.lease, options.heartbeatIntervalMs ?? 30_000)
          .catch(() => undefined);
      }, options.heartbeatIntervalMs);
      const timer = this.heartbeatTimer as unknown as { unref?: () => void };
      timer.unref?.();
    }
  }

  async executeStep<T>(
    context: ExecutionStepContext,
    fn: () => Promise<T>,
  ): Promise<T> {
    const existing = await this.options.client.getStep(
      this.options.lease.execution_id,
      context.opId,
    );
    if (existing) {
      return clone(existing.output) as T;
    }

    const result = await fn();
    await this.options.client.commitStep(
      this.options.lease,
      context.opId,
      context.kind,
      { runId: context.runId, turn: context.turn },
      result as JsonValue,
    );
    this.committedSteps += 1;
    if (this.options.crashAfterSteps === this.committedSteps) {
      throw (
        this.options.crashError?.() ??
        new SyntheticCrashError(this.committedSteps)
      );
    }
    return result;
  }

  async awaitApproval(
    context: ExecutionStepContext,
    request: ApprovalRequest,
  ): Promise<ApprovalDecision> {
    const existing = await this.options.client.getStep(
      this.options.lease.execution_id,
      context.opId,
    );
    if (existing) {
      return toApprovalDecision(existing.output);
    }

    await this.options.client.suspend(this.options.lease, context.opId, {
      kind: "approval",
      request: clone(request) as unknown as JsonValue,
    });
    const suspension =
      this.options.suspension ??
      ((opId: string) => new Error(`approval suspended at ${opId}`));
    throw suspension(context.opId);
  }

  dispose(): void {
    if (this.heartbeatTimer) {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = undefined;
    }
  }
}

function toApprovalDecision(output: JsonValue): ApprovalDecision {
  const value = output as {
    decision?: string;
    reason?: string;
    approved?: boolean;
  };
  if (value.decision === "approved") {
    return { approved: true, reason: value.reason };
  }
  if (value.decision === "denied") {
    return { approved: false, reason: value.reason };
  }
  if (typeof value.approved === "boolean") {
    return { approved: value.approved, reason: value.reason };
  }
  return { approved: false, reason: "unknown approval response" };
}

function clone<T>(value: T): T {
  return structuredClone(value);
}
