# Execution Engine documentation

These pages describe KasiTek Execution 0.1.0 as implemented at this revision. Start with the question you have. Only the quickstart proves a run end to end; the other pages explain behavior, limits and history.

## Run one job

- [Run one durable job over HTTP](../examples/README.md) — submit, lease, journal a step, complete, read back. SQLite, no SDK, no model key.

## Crash recovery and guarantees

- [Crash recovery](execution/recovery.md) — what survives a crash, and what the caller must reconcile.
- [Concepts and guarantees](architecture/concepts.md) — execution, lease, journal and idempotency terms, with the guarantee boundary.
- [Execution lifecycle](execution/lifecycle.md) — execution versus attempt states, and transition invariants.
- [Scheduling and concurrency](execution/concurrency.md) — work selection and process limits.

## Architecture and protocol

- [System context](architecture/context.md) — the engine, its stores and its consumers.
- [Component architecture](architecture/components.md) — server, core, stores and clients.
- [Dependencies and public packages](architecture/dependencies.md) — which crates and packages are public.
- [Durable data and ownership](architecture/data-ownership.md) — which data the engine owns and which the application owns.
- [Security boundaries](architecture/security.md) — what the engine isolates and what remains deployment work.
- [Execution flow](execution/execution-flow.md) — the life of one execution.
- [Protocol journey](execution/sequence.md) — which call acknowledges what, and what a transport timeout does not prove.

## Operate the service

- [Operations index](operations/README.md) — backup and restore, security and limits, store equivalence, runbooks, deployment and soak testing.
- [Helm chart](../charts/execution/README.md) — install, upgrade and scale one tenant.
- [Observability](../observability/README.md) — metrics, alerts and dashboards.

## SDK and crate guides

- [TypeScript SDK](../sdk/typescript/README.md) — `@kasitek/execution-client`, the runtime adapter and replay rules.
- [Rust client](../crates/kasitek-execution-client/README.md) — `kasitek-execution-client`.
- [Contracts crate](../crates/kasitek-execution-contracts/README.md) — `kasitek-execution-contracts`.

## Verification

- [Test strategy](verification/test-strategy.md) — which suites exist and where the evidence lives.
- [Soak and chaos testing](operations/soak-testing.md) — the durability harness and its coverage.
- [Store equivalence](operations/store-equivalence.md) — SQLite and PostgreSQL behavior compared.

## Releases and decisions

- [Changelog](../CHANGELOG.md) — released versions and compare links.
- [Versioning policy](../versioning.md) — tag, workspace/crate, SDK, and pre-1.0 rules.
- [Releasing](../operations/releasing.md) — validation, dry run, publication, and retry procedure.
- [Phase release records](releases/) — dated delivery notes for phases 2 through 8.
- [Architecture decisions](decisions/README.md) — accepted ADRs, kept as dated history.

## Contributing

- [Contributing guide](../CONTRIBUTING.md) — local setup, verification commands and pull requests.
- [Documentation and diagram guide](contributing/documentation.md) — how to change pages, diagrams and decisions.

## Diagram sources

Diagrams are native Mermaid blocks inside the Markdown page they describe, so
the page and the diagram change in one commit and GitHub renders both themes
without a checked-in SVG or a separate source file. There is no separate
diagram directory and no static HTML atlas; if a drawing is needed, add a
fenced `mermaid` block to the page and review it in light and dark mode.
