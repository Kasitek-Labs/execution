# ADR 0009: Agent-native primitives

> Status: accepted · 4 December 2026

## Context

Agent runs need more than a step journal: child runs, inherited budgets, keyed
session state, cost accounting, and resumable client streams. These are generic
durable-execution capabilities with agent-friendly names; they must not turn the
engine into an AI-specific product.

## Decision

- **Execution trees:** `parent_id`, `root_id`, and `depth` are recorded on every
  execution. `submit_child` enforces a maximum depth (8) and direct fan-out (16).
  Cancelling a parent cascades to non-terminal descendants. Budgets are copied
  from the parent at child creation.
- **Budgets/usage:** `Budget` holds optional token and cost caps; `Usage` holds
  accumulated tokens and micros. `charge` is a leased worker operation and emits
  `budget_exceeded` without force-killing the run, so the runtime can wrap up.
  Reservations are best-effort in V1; concurrent children can overshoot the
  parent cap.
- **Keyed state:** each execution has a namespaced string→JSON map. Mutations
  require the current lease, so a fenced attempt cannot write. State is part of
  the aggregate and survives restart.
- **Streaming resumption:** SSE events carry monotonic IDs and the events
  endpoint accepts `?after=N`, so a client can reconnect and replay only the
  missing tail.
- **Approvals and tool idempotency:** typed approval waits and stable step keys
  already provide the durable boundary. Reminder/escalation scheduling and
  provider-level side-effect reversal remain runtime responsibilities.
- **SDK surface:** Rust and TypeScript clients expose children, state, budget,
  usage, contract/impact, and events-after operations. The TypeScript runtime
  adapter stays focused on step replay and approvals.

## Consequences

- The engine remains domain-agnostic; agent semantics live in the SDK/runtime.
- Child budgets are inherited by value, not shared atomically. A future change
  can add reservation ledgers without changing the execution model.
- State writes are single-writer per execution; cross-session shared state needs
  a higher-level store.
- Event replay is bounded by retention; clients must handle a missing tail.

## Verification

- `engine-core/tests/agent.rs`: child tree, depth/root, cascade cancellation,
  budget inheritance, keyed state, usage crossing a budget, child listing.
- `engine-server/tests/http.rs`: children, state, budget, usage, and
  events-after over HTTP.
- Existing crash/fencing tests prove state and usage survive reassignment.
