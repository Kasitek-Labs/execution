# Phase 6 — Run inspector UI

**Status:** complete and on `main`.

This is the phase completion record; the implementation originally landed via
the consolidated stack (#9).

## Delivered

- Static inspector served by `engine-server` at `/ui`
- Run list/filter, detail timeline, steps, attempts, waits, result, events
- Token/cost summary, budget/depth cards, children, keyed state
- Guarded pause/resume/cancel behind an explicit controls toggle
- Deploy-impact target check and paused version re-pin
- Assets embedded in the binary; no separate frontend build

## Verification

```text
cargo test -p engine-server ui_and_assets_are_served   passed
cargo test -p engine-server                           10 passed
```

