# ADR 0001: Worker-driven step journal

> Status: accepted · 4 December 2026
>
> The worker transport is clarified by [ADR 0012](0012-run-invocation-and-ownership.md):
> the engine leases/invokes a run, and the SDK journals steps over a run session;
> per-step HTTP is not the target worker protocol.

## Context

`@kasitek/agent-runtime` runs a TypeScript agent loop and wraps every model and tool call in
`ExecutionAdapter.executeStep(context, fn)`. The engine must make those boundaries durable without
owning the agent loop, the prompt, or the tool semantics. The engine is also general-purpose:
payments, pipelines, and background jobs need the same guarantees.

The open question is where the sequence of work lives. The engine could interpret a submitted
workflow definition, run a deterministic workflow runtime, or persist steps that a worker drives.

## Options

1. **Engine-owned workflow definition** — clients submit a DSL or DAG and the engine decides the
   next operation. Easy for simple jobs; poor fit for arbitrary code and agent loops.
2. **Workflow-as-code runtime** — the engine schedules deterministic workflow tasks and records
   commands, like Temporal. Powerful, but requires a language runtime and a replay engine.
3. **Worker-driven step journal** — the worker owns the sequence; the engine leases an execution,
   records each durable step by a stable operation key, and replays committed steps on resume.

## Decision

Use **Option 3**. An *execution* is one run. An *attempt* is one worker's lease on that run. A
*step* is an opaque operation identified by a stable key chosen by the worker. The engine records
the step's kind, input, output, attempt identity, and fencing token.

The worker drives the sequence. On resume it starts its handler again; each `executeStep` reads the
committed step first and only calls the wrapped function when the step is absent. Waits, timers,
signals, and approvals are also steps that suspend and later commit a result.

Guarantees:

- Attempts are at-least-once.
- A committed step is never re-executed on replay.
- Committed state transitions are exactly-once under the storage transaction.
- External effects are not exactly-once; providers need idempotency keys or reconciliation.

## Consequences

- The engine stays domain-agnostic; "model" and "tool" are just step kinds.
- Stable operation keys are the worker SDK's responsibility.
- Journal payloads must be bounded; large objects use references.
- The engine cannot validate the correctness of the sequence, only its durability.

## Verification

- Deterministic simulation crashes before and after every step commit and proves committed steps
  are skipped.
- A worker crash after an external effect but before commit is documented as an at-least-once
  effect, not silently retried as exactly-once.
