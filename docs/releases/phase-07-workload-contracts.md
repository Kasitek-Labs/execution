# Phase 7 — Workload contracts and deploy impact

**Status:** complete and on `main`.

This is the phase completion record; the implementation originally landed via
the consolidated stack (#9).

## Delivered

- Per-version step contracts (`key` + `kind`)
- Per-execution workload version pinning
- Structural shadow replay against a target version contract
- Breaking/safe deploy-impact report
- Explicit re-pin of a paused execution; rollback via the old contract
- SQLite/PostgreSQL contract persistence, API/client/UI surface

## Verification

```text
cargo test -p engine-core --test versioning   4 passed
cargo test -p engine-server http_deploy_impact_and_version_reassign   passed
```

