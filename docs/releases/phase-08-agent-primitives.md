# Phase 8 — Agent-native primitives

**Status:** complete and on `main`.

This is the phase completion record; the implementation originally landed via
the consolidated stack (#9) and the gap-closure PR (#10).

## Delivered

- Parent/child execution trees, root/depth, depth/fan-out limits
- Cascade cancellation and budget inheritance
- Atomic child budget reservations with usage roll-up
- Leased keyed state per execution
- Approval reminders/escalation metadata and `WaitReminder`
- SSE events with IDs and `?after=N` replay
- Rust/TypeScript client and inspector surfaces

## Verification

```text
cargo test -p engine-core --test agent    6 passed
cargo test -p engine-core --test waits    4 passed
cargo test -p engine-server               10 passed
```

