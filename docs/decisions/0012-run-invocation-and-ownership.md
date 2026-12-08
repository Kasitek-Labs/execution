# ADR 0012: Run invocation model and engine/server ownership

> Status: accepted · 4 December 2026

## Context

The execution-engine draft described an execution-level lease but left the
worker transport ambiguous. The agent runtime and agent server planning threads
clarified the target: a Temporal-style worker/queue model combined with
Restate-style in-worker step journaling. The engine must not be designed around a
chatty per-step HTTP call from an already-running agent loop.

The same review fixed the ownership boundary: the agent server, not the engine,
owns conversations, messages, session trees, `activeAgentId`, authentication and
the public SSE projection.

## Decision

### Execution model

- The engine owns durable run state, leases/fencing, retries, timers, signals,
  suspension and recovery.
- Workers lease or are invoked with a **run**, then execute the runtime loop
  in-process. The engine does not drive individual model/tool calls.
- The runtime journals model, tool, retrieval, approval and other step boundaries
  through an SDK-style journal context. On recovery it replays committed steps
  and continues.
- The primary worker protocol is run-oriented: registration, long-poll/lease or
  engine-invoked run handler, heartbeat, journal append/stream, complete, fail and
  suspend. Per-step HTTP calls are a debug/legacy surface, not the target design.

### Journal and replay

- Journal once per step, never per token.
- Step appends may be brokered over a persistent run session and batched where
  safe; the SDK hides transport from the runtime loop.
- Replay reconstructs state from stable inputs and journaled values. Runtime
  identifiers, timestamps and randomness must be audited and either derived from
  stable inputs or written to the journal before replay.
- Waits, timers, signals and approvals are durable steps/waits, not in-memory
  promises.

### Ownership boundary

- **Agent server owns:** conversations, messages, session tree, `activeAgentId`,
  authentication/tenants, and the public SSE/event projection.
- **Engine owns:** execution journal, attempts/leases, retries, suspension/resume,
  timers, and run execution metadata.
- Do not move conversation or session state into the engine. The engine receives
  opaque step inputs/outputs and references, not the full conversation each turn.

### Child runs and handoffs

- Task, specialist-session and handoff child runs have durable run identities
  linked to the parent.
- Support parent/child execution trees, cancellation cascade, depth/fan-out
  limits and budget inheritance.
- A handoff is a run outcome plus the next run target. The engine does not own
  agent routing or conversation ownership transfer; the server/runtime does.

### Performance

- No per-token journal writes.
- Conversation messages are append-only on the server; do not rewrite full
  conversation state each turn.
- Workers use long-poll/lease; batch journal writes where safe.
- Token streaming (SSE) is server-side and ephemeral; persist final messages and
  checkpoints, not token deltas.

### SDK boundary

- `@kasitek/agent-runtime` is the worker execution SDK.
- The engine worker SDK/adapter is the internal bridge between the runtime loop
  and the engine protocol.
- The public server client SDK comes later from the server OpenAPI contract.
- The worker protocol is versioned. Worker registration/leasing and the
  one-transaction/outbox option with the agent server are explicit contract
  decisions, not assumptions.

## One-transaction and outbox deployment modes

- **Co-located/one-transaction:** the engine core runs in-process with the agent
  server on the same PostgreSQL transaction. Accepting a run and enqueuing its
  execution commit atomically; no outbox gap.
- **Standalone:** the server writes an outbox row and a dispatcher submits it to
  the engine with a stable idempotency key. Delivery is retried; reconciliation
  closes the gap. The run is never reported as running before the engine accepts
  it.

## Consequences

- The existing per-step HTTP endpoints remain useful for debugging and the Rust
  client, but the worker SDK must expose a run-oriented/session API.
- Conversation/session data stays in the server; the engine journal contains only
  execution steps and opaque references.
- Runtime IDs/timestamps/randomness need an explicit determinism audit before
  replay integration.
- The server and engine can ship co-located first, with the outbox path for
  standalone deployments.

## Verification

- A protocol trace for one run shows one lease/invocation, a streamed/batched
  journal session, and terminal completion — not one HTTP request per step.
- Replay tests use the same journaled IDs/timestamps and skip committed steps.
- Server tests prove conversations/messages/session trees are absent from engine
  tables.
- Child-run tests prove parent/root/depth links, cascade cancellation and budget
  inheritance.
