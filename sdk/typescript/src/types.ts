export type JsonValue =
  | null
  | boolean
  | number
  | string
  | JsonValue[]
  | { [key: string]: JsonValue };

export interface ProtocolInfo {
  supported_versions: number[];
  preferred_version: number;
  minimum_supported_version: number;
}

export interface WorkerRegistration {
  protocol_version: number;
  worker_id: string;
  capabilities: string[];
}

export interface Lease {
  execution_id: string;
  attempt_id: string;
  worker_id: string;
  fencing_token: number;
  expires_at: number;
}

export interface StepRecord {
  key: string;
  kind: string;
  input: JsonValue;
  output: JsonValue;
  attempt_id: string;
  fencing_token: number;
  committed_at: number;
}

export interface Execution {
  id: string;
  status: string;
  steps: Record<string, StepRecord>;
  result?: JsonValue | null;
  parent_id?: string | null;
  root_id?: string | null;
  depth?: number;
  budget?: Budget;
  usage?: Usage;
  budget_exceeded?: boolean;
  state?: Record<string, JsonValue>;
  [key: string]: unknown;
}

export interface Budget {
  max_tokens?: number | null;
  max_cost_micros?: number | null;
}

export interface Usage {
  tokens: number;
  cost_micros: number;
}

export interface RetryPolicy {
  max_attempts?: number | null;
  initial_delay_ms?: number;
  multiplier?: number;
  max_delay_ms?: number;
}

export interface SubmitExecution {
  execution_id: string;
  workload: { name: string; version: string };
  input: JsonValue;
  idempotency_key?: string | null;
  retry_policy?: RetryPolicy;
  budget?: {
    max_tokens?: number | null;
    max_cost_micros?: number | null;
  };
}

export type WaitKind =
  | {
      kind: "approval";
      request: JsonValue;
      reminder_at?: number | null;
      escalate_at?: number | null;
      escalation_target?: string | null;
    }
  | { kind: "timer"; deadline: number }
  | { kind: "signal"; name: string }
  | { kind: "child"; execution_id: string };

export type WaitResolution =
  | { resolution: "approved"; data: JsonValue }
  | { resolution: "denied"; reason: string }
  | { resolution: "signal"; name: string; payload: JsonValue }
  | { resolution: "timer_fired"; at: number }
  | { resolution: "child_completed"; result: JsonValue };

export interface SuspendOutcome {
  [key: string]: unknown;
}

export interface ApprovalRequest {
  opId: string;
  runId: string;
  turn: number;
  callId: string;
  toolName: string;
  arguments: JsonValue;
  identity: unknown;
  reason?: string;
}

export interface ApprovalDecision {
  approved: boolean;
  reason?: string;
  decidedBy?: string;
}

export interface ExecutionStepContext {
  opId: string;
  runId: string;
  turn: number;
  kind: string;
  stateSnapshot?: unknown;
}

export interface ExecutionAdapter {
  readonly id: string;
  executeStep<T>(context: ExecutionStepContext, fn: () => Promise<T>): Promise<T>;
  awaitApproval(
    context: ExecutionStepContext,
    request: ApprovalRequest,
  ): Promise<ApprovalDecision>;
  onStateTransition?(state: unknown): Promise<void> | void;
}
