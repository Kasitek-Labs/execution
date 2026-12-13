# kasitek-execution-contracts

Public domain types, protocol contracts, and serializable state for KasiTek
Execution.

The crate has no I/O and is intentionally independent of the engine internals
and storage backends. It defines:

- ids (`ExecutionId`, `AttemptId`, `StepKey`, `WaitId`, `WorkerId`) and
  `Timestamp`;
- submit, lease, attempt, wait, step and execution records, including the pure
  state machine in `execution.rs`;
- `EngineError` and `ExecutionEvent`;
- workload contracts and deploy-impact types;
- protocol negotiation (`PROTOCOL_VERSION`, `negotiate_protocol`) and
  `EXECUTION_SCHEMA_VERSION` for persisted state.

The engine, both stores, the HTTP server, and the clients depend on this crate;
storage adapters implement the separate `Store` port in
`kasitek-execution-core`.
