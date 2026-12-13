# Contributor guide to the documentation

Read the [contributing guide](../../CONTRIBUTING.md) first for local setup, verification commands and the pull-request process. This page covers how to change the pages and diagrams in `docs/`.

Begin with [system context](../architecture/context.md) and [components](../architecture/components.md), then the [execution flow](../execution/execution-flow.md). Read the relevant [lifecycle](../execution/lifecycle.md), [security](../architecture/security.md) and [data ownership](../architecture/data-ownership.md) pages before changing a module. Diagrams are a map, not a substitute for tests or code.

## Documentation changes

- Keep one question per page and per diagram, and label arrows with their meaning.
- Update Markdown, the Mermaid source and the rendered SVG in the same pull request when a contract changes. Render the diagram and check it at narrow and wide widths in both themes; do not let the source and the rendered file describe different systems.
- Mark unresolved decisions explicitly. Link the implementation and test evidence that supports a claim.
- Add or update an [ADR](../decisions/README.md) for a significant trade-off, with reproducible evidence for any performance claim.
- State the revision a claim was checked against. Do not present a proposed design as shipped behavior.

## Verification

From the repository root, run the verification script before opening a pull request:

```bash
./scripts/verify.sh
```

It runs `cargo fmt`, `cargo clippy`, the workspace tests, a server build, the PostgreSQL tests when `TEST_DATABASE_URL` is set, and the TypeScript build and tests when `sdk/typescript/node_modules` exists.

- [Test strategy](../verification/test-strategy.md) maps suites to the behavior they cover.
- [Soak and chaos testing](../operations/soak-testing.md) documents the durability harness.
- [Store equivalence](../operations/store-equivalence.md) compares SQLite and PostgreSQL.

## Where the guidance lives

- Local setup, verification and pull requests: [CONTRIBUTING.md](../../CONTRIBUTING.md).
- Verification script: [`scripts/verify.sh`](../../scripts/verify.sh).
- Architecture decisions and their status: [decisions index](../decisions/README.md).
- Operations and production limits: [operations index](../operations/README.md).

[Documentation index](../README.md)
