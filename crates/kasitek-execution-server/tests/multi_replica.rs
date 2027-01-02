//! Multi-replica proof: three stateless server instances sharing one
//! PostgreSQL store must lease distinct work and complete each other's steps.
//!
//! Requires `TEST_DATABASE_URL`; ignored otherwise (run by the CI
//! `postgres` job with `-- --ignored`).

use kasitek_execution_client::Client;
use kasitek_execution_contracts::{
    ExecutionId, RetryPolicy, StepKey, StepKind, SubmitExecution, WorkerId, WorkloadRef,
};
use kasitek_execution_core::{Engine, SystemClock};
use kasitek_execution_server::{app, AppState, ServerConfig, ServerStore};
use kasitek_execution_store_postgres::PgStore;
use serde_json::json;
use std::collections::HashSet;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

static TEST_LOCK: Mutex<()> = Mutex::const_new(());

async fn start_replica(database_url: &str) -> (String, tokio::task::JoinHandle<()>) {
    let store = PgStore::connect(database_url).await.expect("pg connect");
    let engine = Engine::new(ServerStore::Postgres(store), Box::new(SystemClock));
    let config = ServerConfig {
        auth_token: Some("test-token".to_owned()),
        tenant_id: "test-tenant".to_owned(),
        ..ServerConfig::default()
    };
    let state = AppState::new(engine, config).expect("state");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let handle = tokio::spawn(async move {
        axum::serve(listener, app(state)).await.expect("serve");
    });
    (format!("http://{address}"), handle)
}

fn client(base_url: &str) -> Client {
    Client::new(base_url).with_auth("test-token", "test-tenant")
}

fn submit(id: &str) -> SubmitExecution {
    SubmitExecution {
        execution_id: ExecutionId::from(id),
        workload: WorkloadRef::new("agent", "v1").expect("workload"),
        input: json!({ "question": "hi" }),
        idempotency_key: None,
        retry_policy: RetryPolicy::default(),
        budget: Default::default(),
    }
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn three_replicas_share_one_store_without_duplicate_leases() {
    let _guard = TEST_LOCK.lock().await;
    let database_url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL");
    let store = PgStore::connect(&database_url).await.expect("connect");
    store.reset().await.expect("reset");
    let unique = format!(
        "mr-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );

    let (url1, handle1) = start_replica(&database_url).await;
    let (url2, handle2) = start_replica(&database_url).await;
    let (url3, handle3) = start_replica(&database_url).await;
    let clients = [client(&url1), client(&url2), client(&url3)];

    // Submit through replica 1; all replicas see the same store.
    for i in 0..3 {
        clients[0]
            .submit(&submit(&format!("{unique}-exec-{i}")))
            .await
            .expect("submit");
    }

    // Lease concurrently from all three replicas: each execution exactly once.
    let w1 = WorkerId::from("mr-worker-1");
    let w2 = WorkerId::from("mr-worker-2");
    let w3 = WorkerId::from("mr-worker-3");
    let (l1, l2, l3) = tokio::join!(
        clients[0].lease(&w1, 30_000),
        clients[1].lease(&w2, 30_000),
        clients[2].lease(&w3, 30_000),
    );
    let leases = [
        l1.expect("lease1").expect("work1"),
        l2.expect("lease2").expect("work2"),
        l3.expect("lease3").expect("work3"),
    ];
    let distinct: HashSet<&str> = leases.iter().map(|l| l.execution_id.as_str()).collect();
    assert_eq!(
        distinct.len(),
        3,
        "duplicate leases across replicas: {leases:?}"
    );

    // Kill replica 1; work continues on the others.
    handle1.abort();

    // Commit each step through a *different* replica than the one that leased.
    let lease = &leases[0];
    clients[1]
        .commit(
            lease,
            &StepKey::from("mr-step"),
            &StepKind::from("task"),
            &json!({}),
            &json!({ "v": 1 }),
        )
        .await
        .expect("commit via replica 2");
    let completed = clients[2]
        .complete(lease, &json!({ "done": true }))
        .await
        .expect("complete via replica 3");
    assert_eq!(
        completed.status,
        kasitek_execution_contracts::ExecutionStatus::Completed
    );

    handle2.abort();
    handle3.abort();
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn cross_replica_run_session_lease_wakes_via_listen_notify() {
    let _guard = TEST_LOCK.lock().await;
    let database_url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL");
    let store = PgStore::connect(&database_url).await.expect("connect");
    store.reset().await.expect("reset");

    let (url1, handle1) = start_replica(&database_url).await;
    let (url2, handle2) = start_replica(&database_url).await;
    let client1 = client(&url1);
    let http = reqwest::Client::new();
    let lease_url = format!("{url2}/v1/worker/run-sessions/lease");

    // Allow Replica 2's PgListener to attach before parking the lease request.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let lease_task = tokio::spawn(async move {
        let resp = http
            .post(&lease_url)
            .bearer_auth("test-token")
            .header("x-tenant-id", "test-tenant")
            .json(&json!({
                "worker_id": "mr-notify-worker",
                "lease_ms": 5000,
                "wait_ms": 5000
            }))
            .send()
            .await
            .expect("lease request");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        resp.json::<Option<kasitek_execution_contracts::Lease>>()
            .await
            .expect("lease json")
            .expect("lease from replica 2")
    });

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let submit_at = std::time::Instant::now();
    let id = format!(
        "mr-notify-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    client1
        .submit(&submit(&id))
        .await
        .expect("submit on replica 1");

    let lease = lease_task.await.expect("join replica 2 lease");
    let wake_latency = submit_at.elapsed();
    assert_eq!(lease.execution_id, ExecutionId::from(id));
    assert!(
        wake_latency < std::time::Duration::from_millis(250),
        "expected cross-replica LISTEN/NOTIFY wakeup in <250ms, got {wake_latency:?}"
    );

    handle1.abort();
    handle2.abort();
}
