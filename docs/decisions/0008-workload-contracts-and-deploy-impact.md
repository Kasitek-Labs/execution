# ADR 0008: Workload contracts and deploy impact

> Status: accepted · 4 December 2026

## Context

A live execution replays its committed journal under a pinned workload version.
If a deploy removes or changes a step that an in-flight run already committed, the
run can diverge or fail. A general semantic diff of arbitrary code is not
available, but the engine can compare the structural step surface.

## Decision

- A workload version registers a **contract**: the step keys and kinds it can
  replay (`WorkloadContract`, `StepContract`).
- Every execution pins `workload.version` at submit time. The version does not
  change unless an operator explicitly re-pins a **paused** execution.
- A deploy-impact report compares each live execution's committed steps against
  the target version's contract:
  - missing step key → breaking;
  - same key, different kind → breaking;
  - all committed steps covered → safe.
- This is a **structural shadow replay**, not execution of the target code.
- The UI exposes a target-version check and a "pin version" action for paused
  runs. The API exposes contract registration/read and the impact query.
- Migration hooks and automatic compatible-change detection remain future work.

## Consequences

- Operators can answer "which live runs would break on v2?" before deploying.
- The contract is only as honest as the workload's registration; it does not
  prove semantic compatibility.
- Re-pinning is explicit and requires a pause, so a running attempt cannot
  switch code under itself.
- The engine remains language-agnostic; any worker can register a contract.

## Verification

- `engine-core/tests/versioning.rs`: missing steps are breaking, matching
  contracts are safe, paused re-pin works, re-pin without pause is rejected.
- `engine-server/tests/http.rs`: contract registration, impact query, pause,
  reassign, and resume over HTTP.
- SQLite and PostgreSQL tests prove contracts survive restart.
