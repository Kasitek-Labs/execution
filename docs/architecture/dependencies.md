# Dependencies and public packages

The dependency direction is fixed: `contracts` has no workspace dependencies,
`core` builds on `contracts`, both stores build on `contracts` and `core`, and
only the server and CLI select a store. This table is checked against every
`Cargo.toml` in the workspace and `sdk/typescript/package.json`.

| Package | Public | Workspace dependencies | Main external dependencies |
|---|---|---|---|
| `kasitek-execution-contracts` | crates.io | none | `serde`, `serde_json`, `thiserror` |
| `kasitek-execution-client` | crates.io | `contracts` | `reqwest` with JSON, `hmac`, `sha2`, `hex`, `serde`, `serde_json`, `thiserror` |
| `kasitek-execution-core` | internal, `publish = false` | `contracts` | `serde`, `serde_json`, `async-trait`; `tokio` only for tests |
| `kasitek-execution-store-sqlite` | internal | `contracts`, `core` | `rusqlite` with bundled SQLite, `serde_json`, `async-trait` |
| `kasitek-execution-store-postgres` | internal | `contracts`, `core` | `sqlx` (PostgreSQL, tokio-rustls), `serde_json`, `async-trait`, `tokio` |
| `kasitek-execution-server` | internal | `contracts`, `core`, `store-sqlite`, `store-postgres` | `axum`, `axum-server` with rustls, `tower` limit, `aes-gcm`, `base64`, `regex`, `hmac`, `sha2`, `hex`, `subtle`, the OpenTelemetry/tracing stack, `rustls`, `tokio`, `futures-util` |
| `kasitek-execution-cli` | internal | `contracts`, `core`, `store-sqlite` | `clap` with derive, `serde_json`, `tokio`; `tempfile` for tests |
| `@kasitek/execution-client` | npm, `publishConfig.access = public` | none | No runtime dependencies; `typescript` for build and test only |

The server also lists `kasitek-execution-client` as a **dev-dependency** for its
HTTP tests. That does not make the client depend on the server.

## Edges

Each line reads "`from` depends on `to`". There is no path from `contracts`,
`core` or either store to the server, the client, the CLI or the TypeScript
package. A store implements the port defined in `core`; it never calls the
engine back.

```text
core           -> contracts
store-sqlite   -> contracts, core
store-postgres -> contracts, core
server         -> contracts, core, store-sqlite, store-postgres
cli            -> contracts, core, store-sqlite
client         -> contracts
```

## Choosing a package

- Application code that talks to a running server over HTTP uses
  `kasitek-execution-client` (Rust) or `@kasitek/execution-client`
  (TypeScript). Both target the execution HTTP API, not an Agent Server
  contract.
- Worker code in Rust uses the client's lease, heartbeat, step and terminal
  methods. The TypeScript SDK adds the `DurableExecutionAdapter` that checks
  `GET /v1/executions/:id/steps/:key` before running a step.
- A host that embeds the engine links `kasitek-execution-core` and supplies a
  `Store`, normally `kasitek-execution-store-sqlite`. Both crates are internal
  (`publish = false`), so this is a from-source integration in the workspace.
  It does not get the HTTP server's authentication, limits or payload codec.
- Only `kasitek-execution-server` and `kasitek-execution-cli` choose a concrete
  store. `ServerStore` is an enum over SQLite and PostgreSQL; the CLI opens
  SQLite directly.

`@kasitek/runtime` is a separate sibling package, not a dependency of this
workspace or of the TypeScript SDK. The SDK's adapter satisfies the runtime's
`ExecutionAdapter` interface structurally, and the SDK README example passes it
to `createAgentRuntime`. Install the runtime in the host application if you use
that loop; it is not pulled in by `@kasitek/execution-client`.

Manifest facts: the workspace is version `0.1.0`, edition 2021, minimum Rust
1.91, and forbids `unsafe_code`. Binaries are `kasitek-execution-server` and
`kasitek-execution`.

[Component map](components.md) ·
[TypeScript SDK](../../sdk/typescript/README.md) ·
[Rust client](../../crates/kasitek-execution-client/README.md) ·
[Contracts crate](../../crates/kasitek-execution-contracts/README.md) ·
[Documentation index](../README.md)
