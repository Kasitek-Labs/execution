# kasitek-execution-client

Rust HTTP client for KasiTek Execution. It covers submit, lease, heartbeat,
step commit, complete/fail/suspend, waits and signals, inspection, purge, and
the workload-contract and versioning routes.

```rust,no_run
use kasitek_execution_client::Client;
use kasitek_execution_contracts::{ExecutionId, WorkerId};

let token = std::env::var("ENGINE_AUTH_TOKEN").unwrap_or_default();
let client = Client::new("http://127.0.0.1:8080")
    .with_auth(token, "default");

let lease = client
    .lease(&WorkerId::from("worker-1"), 30_000)
    .await?;
let execution = client.get(&ExecutionId::from("exec-1")).await?;
```

Use `with_worker_secret` when `ENGINE_WORKER_SECRET` is set on the server;
worker requests are then signed automatically. The client uses the per-step
routes (`/v1/worker/lease`, `/steps`, `/complete`), not the run-session routes,
and never ticks the engine: call `tick()` from your scheduler so lease expiry,
retries and timers advance. Completion and failure are not retried for you.

See the repository `docs/operations/security.md` for authentication, payload
and worker-signature rules.
