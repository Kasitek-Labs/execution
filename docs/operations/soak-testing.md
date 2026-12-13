# Soak and chaos testing

Durability proof for the engine: run a continuous
submit → lease → commit → complete workload while periodically killing
the server mid-flight, then assert nothing committed was lost.

## Harness

`scripts/soak.py` (stdlib-only Python) drives a real server binary:

```bash
cargo build -p kasitek-execution-server
python3 scripts/soak.py --seconds 45 --chaos-every 12   # short smoke (~1 min)
python3 scripts/soak.py --seconds 43200 --chaos-every 1800   # overnight (~12 h)
python3 scripts/soak.py --seconds 86400 --chaos-every 3600 --port 18123  # full 24 h
```

What it does per iteration: submit executions, lease+commit+complete each
through the HTTP/worker protocol. Every `--chaos-every` seconds it
**SIGKILLs** the server and restarts it on the same store. At the end it
drains remaining work, then verifies every submitted execution:

- readable after all restarts (`lost` must be empty)
- completed executions still report `completed`

The summary JSON (`submitted`, `completed`, `lost`, `restarts`) is the
evidence record; the server log is kept in the temp store dir it prints.

The harness never calls `/v1/admin/tick`. An attempt killed mid-lease stays
`running`; the final drain leases `ready` work only, and the check requires
every submitted execution to remain readable. That is the durability claim it
tests — not automatic lease recovery.

## Chaos matrix

| Fault | Covered by |
|---|---|
| Kill worker (client dies mid-step) | Lease expiry path — covered by engine tests; harness restarts server instead to also cover store durability |
| Kill engine (SIGKILL) | Harness chaos restart |
| Kill PostgreSQL | Store-level tests + CI `postgres` job; full-process version needs a compose staging env |
| Network partition | Not covered by the local harness (single-node SQLite) — exercise in staging with `tc`/firewall rules |
| Clock skew | Manual clock in unit tests; staged run can skew the host clock |
| Disk full | Manual staging check (fill the store volume, expect store errors, not corruption) |

## Stages

1. **Short smoke (minutes)** — harness defaults; run before/after refactors.
   Evidence 2026-12-11: 45 s run, 456 submitted/completed, 3 SIGKILL
   restarts, 0 lost.
2. **Overnight (8–12 h)** — unattended run on a spare machine or staging
   namespace; check the summary JSON in the morning. Catches leaks and
   slow degradation.
3. **24 h+ staging run** — prod-like shape (PostgreSQL, deployment
   blueprint), required before any duration-based durability claim.

Measure recovery time from the server log timestamps if you need SLO
numbers; the harness prints only totals by design.
