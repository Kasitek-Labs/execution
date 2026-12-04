# ADR 0007: Run inspector UI

> Status: accepted · 4 December 2026

## Context

A durable engine is only credible if operators can see what happened: which step
was committed, which attempt was fenced, what is waiting, and why a run failed.
SQL and CLI access cover developers; an operator needs a legible timeline.

The engine already exposes the public HTTP API and SSE event stream. A separate
frontend build pipeline would duplicate infrastructure and delay V1.

## Decision

- Serve a small static inspector from `engine-server` at `/ui`.
- Embed `index.html`, `styles.css`, and `app.js` in the binary with
  `include_str!`; no Node build step for the inspector.
- The UI is a pure API client. It uses the same bearer token, tenant header, and
  endpoints as the CLI/SDK. It has no privileged backend.
- Default is read-only. A local "Enable controls" toggle unlocks cancel, pause,
  and resume; each action still requires server auth.
- Show run list/filter, status, workload/version, steps, attempts, wait, result,
  events, token/cost summary, and live runs on the same workload version.
- The deploy-impact card is a placeholder until Phase 7 adds step-contract hashes
  and shadow replay.

## Consequences

- No separate frontend deployment or build artifact to keep in sync.
- The UI can be embedded in the agent server UI later by reusing the same API.
- Large step outputs are rendered on demand; redaction rules belong to the
  server/API layer, not the client.
- Real-time updates use periodic refresh in V1; SSE live tail can replace it.

## Verification

- `engine-server/tests/http.rs` asserts `/ui`, `/ui/app.js`, and `/ui/styles.css`
  are served.
- Manual flow: start the server, open `/ui`, enter token/tenant, inspect a run,
  and exercise pause/resume/cancel with controls enabled.
