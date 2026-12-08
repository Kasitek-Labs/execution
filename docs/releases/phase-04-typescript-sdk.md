# Phase 4 — TypeScript SDK and runtime adapter

**Status:** complete and on `main`.

This is the phase completion record; the implementation originally landed via
the consolidated stack (#9).

## Delivered

- `sdk/typescript`: `EngineClient`
- `DurableExecutionAdapter` for `@kasitek/agent-runtime`
- Step replay, approval suspension, heartbeat, worker signing
- End-to-end crash/resume test against the Rust server

## Verification

```text
pnpm build   OK
pnpm test    1 passed
```

The e2e test crashes after the tool step, resumes with the same `runId`, and
asserts model calls = 2 and tool calls = 1.

