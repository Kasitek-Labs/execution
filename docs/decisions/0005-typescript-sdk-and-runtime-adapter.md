# ADR 0005: TypeScript SDK and runtime execution adapter

> Status: accepted · 4 December 2026

## Context

`@kasitek/agent-runtime` is a TypeScript library. Its `ExecutionAdapter` wraps
every model and tool call with `executeStep(context, fn)` and suspends approvals with
`awaitApproval(context, request)`. The engine is Rust and must stay language-neutral.

The adapter needs an execution lease, a stable operation key, and a way to
replay committed outputs without invoking the wrapped function.

## Decision

- `sdk/typescript` is a **client**, not an engine implementation.
- `EngineClient` covers the HTTP and worker API.
- `DurableExecutionAdapter` is bound to one `Lease` and one execution.
- `executeStep` first reads the committed step; if present, it returns the
  journaled output. Otherwise it runs the function, commits the result, and
  returns it.
- `awaitApproval` reads a committed approval step; if absent, it suspends the
  execution and throws the host-provided suspension error (the runtime's
  `ApprovalSuspensionSignal`).
- The host must reuse the same `runId` when resuming, because operation IDs are
  derived from it.
- The SDK does not import runtime types at build time. The adapter matches the
  runtime structurally; the suspension error is injected by the host.

## Consequences

- Model and tool steps are not repeated after a crash once committed.
- A crash after an external effect but before the step commit may repeat the
  effect; this is documented at-least-once behavior.
- The adapter is stateless except for the heartbeat timer and crash-test counter.
- The engine remains usable from any language with an HTTP client.

## Verification

- `sdk/typescript/test/durability.test.mjs` starts the Rust server, runs a
  scripted model/tool agent through the adapter, crashes after the tool step,
  resumes with the same `runId`, and asserts the model and tool calls are not
  repeated.
- The first run returns `Failed`; the resumed run returns `Completed`.
