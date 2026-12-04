# Architecture decisions

> Status: proposed v0.1. Validate against implementation as it evolves.

Use short numbered architecture decision records (ADRs). Status: proposed, accepted, superseded or rejected. A diagram does not constitute acceptance of a design decision.

## Accepted

- [0001: Worker-driven step journal](0001-worker-driven-step-journal.md)
- [0002: Storage and deployment model](0002-storage-and-deployment.md)
- [0003: Worker protocol, leases, and fencing](0003-worker-protocol-leases-fencing.md)
- [0004: SQLite store layout and atomic events](0004-sqlite-store-and-atomic-events.md)
- [0005: TypeScript SDK and runtime execution adapter](0005-typescript-sdk-and-runtime-adapter.md)
- [0006: PostgreSQL store and concurrent leasing](0006-postgres-store.md)
- [0007: Run inspector UI](0007-run-inspector-ui.md)
- [0008: Workload contracts and deploy impact](0008-workload-contracts-and-deploy-impact.md)
- [0009: Agent-native primitives](0009-agent-primitives.md)
- [0010: V1 hardening and release boundary](0010-v1-hardening.md)
- [0011: Tenant protection, signed workers, and OTel](0011-tenant-protection-and-signed-workers.md)
- [0012: Run invocation model and engine/server ownership](0012-run-invocation-and-ownership.md)

## Template

- Context: problem and constraints.
- Options: alternatives and relevant evidence.
- Decision: chosen option and status.
- Consequences: benefits, costs, risks and migration implications.
- Verification: tests, benchmark links and review criteria.
