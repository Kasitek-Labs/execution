# System context

KasiTek Execution coordinates durable work. A caller submits an execution, a
worker takes a time-bounded lease on it, records step results in a journal, and
the engine commits state and events to one store. The engine does not run
workload code and has no model call, conversation or agent entity.

Two boundaries matter when you place it in a system:

- **The engine never pushes work.** A worker asks for the next ready execution
  through `POST /v1/worker/lease`, or long-polls
  `/v1/worker/run-sessions/lease`. Selection is `Store::claim_next`, ordered by
  creation time and id. There is no scheduler process, queue broker or
  assignment channel.
- **The store is the only durable authority.** The HTTP server holds
  `Arc<Engine<ServerStore>>` and commits through `Store::insert`, `update` and
  `claim_next`. Workers hold a lease, not a database connection.

## Deployment shapes

| Shape | Process and storage | What changes for the caller |
|---|---|---|
| Embedded library | Link `kasitek-execution-core` into a host process. `Engine<S: Store>` takes any `Store`; `SqliteStore` opens a file, and `InMemoryStore` is available for tests and simulation. The core crate is `publish = false`, so this is a from-source integration today, not a crates.io package. | No HTTP, bearer auth, rate limit or payload codec unless the host adds them. The host calls `Engine` methods directly and must provide its own worker transport. |
| Server with SQLite | One `kasitek-execution-server` process on one SQLite file. The store serializes writers through one `Mutex<Connection>`; WAL and `synchronous=FULL` are enabled. | Suitable for local development and single-node installs. Multiple processes sharing one file are neither tested nor supported. |
| Server with PostgreSQL | One or more server replicas on a shared database. Leasing uses `FOR UPDATE SKIP LOCKED`; each execution update takes a row lock. | The production shape for more than one replica. Replicas are stateless per request. The multi-replica test is `#[ignore]` without `TEST_DATABASE_URL`, so a default `cargo test` does not exercise it. |

The SQLite and PostgreSQL stores implement the same `Store` port and commit
execution state with its events in one transaction. The server picks the store
at startup: `DATABASE_URL` selects PostgreSQL, otherwise `ENGINE_DB` selects the
SQLite file ([`main.rs`](../../crates/kasitek-execution-server/src/main.rs)).

## Consumers

- **General host applications** submit opaque workloads over the execution HTTP
  API. Payments, pipelines and scheduled jobs use the same execution and step
  abstractions as agent runs.
- **An Agent Server is an optional consumer.** It can submit a run, resolve
  approvals, and map execution results into its own conversation model. It is
  not required, and the engine stores no conversation or prompt state.
- **Workers** are application processes that pull leases. The Rust client
  (`kasitek-execution-client`), the TypeScript package
  (`@kasitek/execution-client`) and direct HTTP calls are the shipped worker
  paths.

The division of durable data is in
[data ownership](data-ownership.md). The package edges are in
[dependencies](dependencies.md).

## Diagram

```mermaid
flowchart LR
    subgraph Callers["Callers"]
        H["Host App"]
        A["Agent Server (optional)"]
        O["Operator / CLI"]
    end

    subgraph Workers["Workers"]
        W["Worker (Rust / TS SDK)"]
    end

    subgraph Engine["KasiTek Execution"]
        S["HTTP Server<br/>kasitek-execution-server<br/>/v1/* · /ui · /metrics"]
    end

    subgraph Stores["Durable Store"]
        Q[("SQLite<br/>single process")]
        G[("PostgreSQL<br/>multi-replica")]
    end

    X["External Providers"]

    H -->|"submit / inspect / tick"| S
    A -->|"submit / approve / tick"| S
    O -->|"tick / inspect"| S
    W -->|"PULL lease, commit steps, complete"| S
    W -->|"side effects (key K)"| X
    S -->|"atomic state + events"| Q
    S -->|"atomic state + events"| G
```

Every arrow points toward the server or the provider; no arrow leaves the
server toward a worker, because the engine never pushes work. Workers call
providers directly, so external effects sit outside the engine boundary and
outside its transaction.

[Component map](components.md) ·
[Execution flow](../execution/execution-flow.md) ·
[Documentation index](../README.md)
