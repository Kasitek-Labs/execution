# ADR 0002: Storage and deployment model

> Status: accepted · 4 December 2026

## Context

Restate-style engines treat a replicated log as the durability layer and materialize state locally.
That is excellent for high-throughput, general-purpose workloads, but it makes the engine a separate
stateful system with its own disks, snapshots, consensus, and operational surface.

KasiTek's target is a self-hostable agent stack. The agent server already requires PostgreSQL for
tenants, conversations, runs, outbox, and projections. We need to decide what the engine uses for
durability and how it is deployed.

## Options

1. **Custom replicated log + materialized state** — highest throughput and cleanest scale-out;
   years of distributed-systems work and a second stateful system to operate.
2. **PostgreSQL as the system of record** — transactions, row locks, `SKIP LOCKED`, proven backups;
   lower throughput ceiling, but ample for agent workloads where model calls dominate.
3. **Embedded SQLite only** — zero infrastructure and excellent local development; not a server
   system of record.

## Decision

Use **PostgreSQL as the V1 system of record**, with **SQLite as the embedded/local store**. Both sit
behind the same `Store` port. There is no custom log, consensus layer, or partition processor in V1.

Deployment modes:

- **Embedded/local** — SQLite file, one process, used by the CLI, tests, and local agents.
- **Server** — PostgreSQL, one engine binary, workers connect over the worker protocol.
- **Co-located** — the engine core runs in the same process and database as the agent server, so
  accepting a run and enqueuing its execution commit in one transaction.

A future dedicated-log backend can implement the same port if measured throughput requires it.

## Consequences

- V1 is operationally simple: one database, one binary, one backup/restore story.
- Throughput is bounded by PostgreSQL; this is acceptable for agent and business workloads.
- The `Store` port must express atomic transitions, not just CRUD, or the Postgres implementation
  will leak into the core.
- Embedded mode needs a single-writer assumption for SQLite.

## Verification

- The same conformance suite runs against the in-memory, SQLite, and PostgreSQL stores.
- Crash/restart tests prove accepted work survives.
- A co-located transaction test proves run acceptance and execution enqueue cannot diverge.
