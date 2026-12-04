# ADR 0003: Worker protocol, leases, and fencing

> Status: accepted · 4 December 2026
>
> The run-oriented transport and ownership boundary are clarified by
> [ADR 0012](0012-run-invocation-and-ownership.md). The lease/fencing semantics
> below still apply; the per-step `commit_step` calls are an SDK/debug surface,
> not the primary worker protocol.

## Context

Workers execute untrusted application code and can crash, pause, or lose connectivity at any point.
The engine must decide who owns an execution, when ownership expires, and which results may commit.
It must also avoid holding a worker slot while an execution waits on a human, timer, or signal.

## Options

1. **Push dispatch with no leases** — the engine sends work and trusts the worker to report. Simple,
   but a stalled worker blocks progress and late results can corrupt state.
2. **Per-operation dispatch** — the engine assigns individual steps. Clean isolation, but it cannot
   host a long-running agent loop that calls many steps in one handler.
3. **Execution-level lease with fencing** — a worker leases a run, drives its steps, heartbeats, and
   loses ownership when the lease expires. Every commit carries the attempt identity and a
   monotonic fencing token.

## Decision

Use **Option 3**.

- Workers pull work: `lease`, `heartbeat`, `commit_step`, `fail`, `complete`, `suspend`.
- A lease contains `execution_id`, `attempt_id`, `worker_id`, `fencing_token`, and `expires_at`.
- Every mutating call carries the full lease. The engine checks the current attempt and fencing
  token and rejects expired or superseded attempts.
- A lease expiry creates a retryable failure and a new attempt with a higher fencing token.
- A waiting execution releases its worker slot. Approval, timer, and signal waits are persisted;
  resolution makes the execution ready for a new lease.
- Cancellation is a committed terminal transition; a late result from a fenced attempt is rejected.
- The worker protocol is versioned HTTP/JSON with SSE for events. Auth is a service token plus a
  tenant/principal scope; workers are signed and scoped.

## Consequences

- Ownership is explicit and auditable.
- A worker crash may repeat an uncommitted external effect; this is at-least-once, not exactly-once.
- Heartbeats must be cheap; the Postgres store uses a single conditional update.
- A long wait does not consume a worker, which is required for human approvals.

## Verification

- Two workers race for one execution: one lease wins, the other gets no work.
- A stale worker cannot commit after lease expiry or reassignment.
- A crash before commit repeats the step; a crash after commit skips it.
- A waiting execution consumes no worker slot and resumes on approval, timer, or signal.
