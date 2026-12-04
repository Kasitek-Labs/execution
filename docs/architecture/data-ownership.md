# Durable data and ownership

> Status: proposed v0.1. Validate against implementation as it evolves.

The engine is authoritative for execution IDs, state transitions, progress, ready work, timers, retries and attempt ownership. Application domain records and external effects remain outside its storage. A projection of status or events is derived from committed state and may lag.

## Ownership boundary with the Agent Server

| Data | Authority |
|---|---|
| Conversations, messages, session tree, `activeAgentId` | Agent Server |
| Authentication, tenants, grants | Agent Server |
| Public SSE/event projection | Agent Server |
| Execution journal, attempts/leases, retries, suspension, timers | Execution Engine |
| Opaque step inputs/outputs and references | Execution Engine journal |

The engine must not store conversation or session state. It receives opaque step
payloads/references, not the full conversation each turn. A handoff is a run
outcome plus a target; the server/runtime owns routing and conversation ownership.

An atomic transition must not lose ready work when state advances; if separate persistence systems are used, define reconciliation or transactional publication. Establish retention, compaction, backup and restore policies that preserve required recovery history.

Do not put credentials or unnecessary business payloads into execution records. Define payload size limits and opaque references where appropriate.

## Diagram

![Durable data and ownership](../diagrams/05-data-flow.svg)

[Editable Mermaid source](../diagrams/05-data-flow.mmd) · [Documentation index](../README.md)
