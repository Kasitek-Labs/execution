use kasitek_execution_client::{Client, ClientError};
use kasitek_execution_contracts::{
    Budget, ExecutionId, RetryPolicy, StepContract, StepKey, StepKind, SubmitExecution, WaitKind,
    WaitResolution, WorkerId, WorkloadRef,
};
use kasitek_execution_core::{Engine, SystemClock};
use kasitek_execution_server::{app, AppState, ServerConfig, ServerStore};
use kasitek_execution_store_sqlite::SqliteStore;
use serde_json::json;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    start_server_with(ServerConfig {
        auth_token: Some("test-token".to_owned()),
        tenant_id: "test-tenant".to_owned(),
        ..ServerConfig::default()
    })
    .await
}

async fn start_server_with(config: ServerConfig) -> (String, tokio::task::JoinHandle<()>) {
    let store = SqliteStore::in_memory().expect("store");
    let engine = Engine::new(ServerStore::Sqlite(store), Box::new(SystemClock));
    let state = AppState::new(engine, config).expect("state");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let handle = tokio::spawn(async move {
        axum::serve(listener, app(state)).await.expect("server");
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
        budget: kasitek_execution_contracts::Budget::default(),
    }
}

#[tokio::test]
async fn http_worker_round_trip_and_sse_replay() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);

    let execution = client.submit(&submit("exec-1")).await.expect("submit");
    assert_eq!(
        execution.status,
        kasitek_execution_contracts::ExecutionStatus::Ready
    );

    let first = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    let step = client
        .commit(
            &first,
            &StepKey::from("step-1"),
            &StepKind::from("task"),
            &json!({}),
            &json!({ "value": 1 }),
        )
        .await
        .expect("commit");
    assert_eq!(step.output, json!({ "value": 1 }));

    let completed = client
        .complete(&first, &json!({ "done": true }))
        .await
        .expect("complete");
    assert_eq!(
        completed.status,
        kasitek_execution_contracts::ExecutionStatus::Completed
    );

    let events = client
        .events(&ExecutionId::from("exec-1"))
        .await
        .expect("events");
    assert_eq!(events.len(), 5);
    assert!(matches!(
        events.first(),
        Some(kasitek_execution_contracts::ExecutionEvent::Accepted { .. })
    ));
    assert!(matches!(
        events.last(),
        Some(kasitek_execution_contracts::ExecutionEvent::Completed { .. })
    ));

    handle.abort();
}

#[tokio::test]
async fn http_rejects_stale_attempts_and_bad_auth() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    client.submit(&submit("exec-1")).await.expect("submit");
    let lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    client.complete(&lease, &json!({})).await.expect("complete");

    let error = client
        .commit(
            &lease,
            &StepKey::from("late"),
            &StepKind::from("task"),
            &json!({}),
            &json!({}),
        )
        .await
        .expect_err("stale commit");
    assert!(matches!(error, ClientError::Api { status: 409, .. }));

    let unauthorized = Client::new(&base_url).with_auth("wrong", "test-tenant");
    let error = unauthorized.list().await.expect_err("unauthorized");
    assert!(matches!(error, ClientError::Api { status: 401, .. }));

    let wrong_tenant = Client::new(&base_url).with_auth("test-token", "other");
    let error = wrong_tenant.list().await.expect_err("tenant");
    assert!(matches!(error, ClientError::Api { status: 403, .. }));

    handle.abort();
}

#[tokio::test]
async fn http_approval_wait_round_trip() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    client.submit(&submit("exec-1")).await.expect("submit");
    let lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");

    let outcome = client
        .suspend(
            &lease,
            &StepKey::from("approval-1"),
            &WaitKind::Approval {
                request: json!({ "tool": "charge" }),
                reminder_at: None,
                escalate_at: None,
                escalation_target: None,
            },
        )
        .await
        .expect("suspend");
    let wait_id = match outcome {
        kasitek_execution_contracts::SuspendOutcome::Waiting(wait) => wait.id,
        other => panic!("expected waiting, got {other:?}"),
    };

    assert!(client
        .lease(&WorkerId::from("worker-2"), 30_000)
        .await
        .expect("lease")
        .is_none());

    client
        .resolve_wait(
            &ExecutionId::from("exec-1"),
            &wait_id,
            &WaitResolution::Approved {
                data: json!({ "ok": true }),
            },
        )
        .await
        .expect("resolve");

    let lease = client
        .lease(&WorkerId::from("worker-2"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    let step = client
        .get(&ExecutionId::from("exec-1"))
        .await
        .expect("execution");
    assert!(step.steps.contains_key(&StepKey::from("approval-1")));
    client
        .complete(&lease, &json!({ "approved": true }))
        .await
        .expect("complete");

    handle.abort();
}

#[tokio::test]
async fn http_two_workers_race_for_one_execution() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    client.submit(&submit("exec-1")).await.expect("submit");

    let worker_one = WorkerId::from("worker-1");
    let worker_two = WorkerId::from("worker-2");
    let (first, second) = tokio::join!(
        client.lease(&worker_one, 30_000),
        client.lease(&worker_two, 30_000)
    );
    let first = first.expect("first lease");
    let second = second.expect("second lease");
    assert_eq!(
        usize::from(first.is_some()) + usize::from(second.is_some()),
        1
    );

    tokio::time::sleep(Duration::from_millis(10)).await;
    handle.abort();
}

#[tokio::test]
async fn ui_and_assets_are_served() {
    let (base_url, handle) = start_server().await;
    let html = reqwest::get(format!("{base_url}/ui")).await.expect("ui");
    assert_eq!(html.status(), 200);
    let html = html.text().await.expect("html");
    assert!(html.contains("Run inspector"));

    let javascript = reqwest::get(format!("{base_url}/ui/app.js"))
        .await
        .expect("javascript");
    assert_eq!(javascript.status(), 200);
    assert!(javascript.text().await.expect("js").contains("loadRuns"));

    let css = reqwest::get(format!("{base_url}/ui/styles.css"))
        .await
        .expect("css");
    assert_eq!(css.status(), 200);
    handle.abort();
}

#[tokio::test]
async fn http_deploy_impact_and_version_reassign() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    client
        .register_contract(
            "agent",
            "v2",
            &[],
            &[StepContract {
                key: StepKey::from("step-a"),
                kind: StepKind::from("model"),
            }],
        )
        .await
        .expect("register contract");

    client.submit(&submit("exec-1")).await.expect("submit");
    let lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    client
        .commit(
            &lease,
            &StepKey::from("step-a"),
            &StepKind::from("model"),
            &json!({}),
            &json!({ "ok": true }),
        )
        .await
        .expect("commit");

    let impact = client
        .deploy_impact("agent", "v1", "v2")
        .await
        .expect("impact");
    assert!(impact.target_contract_found);
    assert!(impact.breaking.is_empty());
    assert_eq!(impact.safe.len(), 1);

    client
        .pause(&ExecutionId::from("exec-1"))
        .await
        .expect("pause");
    let reassigned = client
        .reassign_version(&ExecutionId::from("exec-1"), "v2")
        .await
        .expect("reassign");
    assert_eq!(reassigned.workload.version, "v2");
    assert!(reassigned.paused);
    let resumed = client
        .resume(&ExecutionId::from("exec-1"))
        .await
        .expect("resume");
    assert!(!resumed.paused);

    let lease = client
        .lease(&WorkerId::from("worker-2"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    client
        .complete(&lease, &json!({ "done": true }))
        .await
        .expect("complete");
    handle.abort();
}

#[tokio::test]
async fn http_children_state_budget_and_usage() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    let parent = client.submit(&submit("parent")).await.expect("parent");
    let child = client
        .submit_child(&parent.id, &submit("child"))
        .await
        .expect("child");
    assert_eq!(child.parent_id.as_ref(), Some(&parent.id));
    let children = client.children(&parent.id).await.expect("children");
    assert_eq!(children.len(), 1);

    client
        .set_budget(
            &child.id,
            &Budget {
                max_tokens: Some(5),
                max_cost_micros: None,
            },
        )
        .await
        .expect("budget");

    let parent_lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("parent work");
    client
        .complete(&parent_lease, &json!({}))
        .await
        .expect("parent complete");

    let lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("child work");
    client
        .set_state(&lease, "cart", &json!({ "items": 2 }))
        .await
        .expect("set state");
    let state = client.get_state(&child.id).await.expect("state");
    assert_eq!(state["cart"]["items"], 2);

    let charged = client.charge(&lease, 6, 0).await.expect("charge");
    assert!(charged.budget_exceeded);
    assert_eq!(charged.usage.tokens, 6);

    let all = client.events(&child.id).await.expect("events");
    let after = client
        .events_after(&child.id, 2)
        .await
        .expect("events after");
    assert!(after.len() < all.len());
    assert!(!after.is_empty());

    client
        .delete_state(&lease, "cart")
        .await
        .expect("delete state");
    assert!(client.get_state(&child.id).await.expect("state").is_empty());
    client.complete(&lease, &json!({})).await.expect("complete");
    handle.abort();
}

#[tokio::test]
async fn metrics_and_purge_endpoints() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    client.submit(&submit("exec-1")).await.expect("submit");
    let lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    client.complete(&lease, &json!({})).await.expect("complete");

    let purged = client.purge(u64::MAX).await.expect("purge");
    assert_eq!(purged["purged"], 1);
    let error = client
        .get(&ExecutionId::from("exec-1"))
        .await
        .expect_err("purged");
    assert!(matches!(error, ClientError::Api { status: 404, .. }));

    let metrics = reqwest::get(format!("{base_url}/metrics"))
        .await
        .expect("metrics");
    assert_eq!(metrics.status(), 200);
    let body = metrics.text().await.expect("body");
    assert!(body.contains("engine_http_requests_total"));
    assert!(body.contains("engine_executions_total"));
    handle.abort();
}

#[tokio::test]
async fn rate_limit_is_configurable() {
    let (base_url, handle) = start_server_with(ServerConfig {
        auth_token: Some("test-token".to_owned()),
        tenant_id: "test-tenant".to_owned(),
        rate_limit_per_minute: 1,
        ..ServerConfig::default()
    })
    .await;
    let client = client(&base_url);
    client
        .submit(&submit("exec-1"))
        .await
        .expect("first request");
    let error = client
        .submit(&submit("exec-2"))
        .await
        .expect_err("second request");
    assert!(matches!(error, ClientError::Api { status: 429, .. }));
    handle.abort();
}

#[tokio::test]
async fn signed_worker_requests_are_enforced() {
    let (base_url, handle) = start_server_with(ServerConfig {
        auth_token: Some("test-token".to_owned()),
        tenant_id: "test-tenant".to_owned(),
        worker_secret: Some("worker-secret".to_owned()),
        ..ServerConfig::default()
    })
    .await;
    let unsigned = client(&base_url);
    unsigned.submit(&submit("exec-1")).await.expect("submit");
    let error = unsigned
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect_err("unsigned worker");
    assert!(matches!(error, ClientError::Api { status: 401, .. }));

    let signed = client(&base_url).with_worker_secret("worker-secret");
    let lease = signed
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    signed
        .commit(
            &lease,
            &StepKey::from("step-1"),
            &StepKind::from("task"),
            &json!({}),
            &json!({}),
        )
        .await
        .expect("commit");
    signed
        .complete(&lease, &json!({ "done": true }))
        .await
        .expect("complete");
    handle.abort();
}

#[tokio::test]
async fn payloads_are_redacted_and_encrypted_at_rest() {
    let (base_url, handle) = start_server_with(ServerConfig {
        auth_token: Some("test-token".to_owned()),
        tenant_id: "test-tenant".to_owned(),
        tenant_key: Some("22".repeat(32)),
        ..ServerConfig::default()
    })
    .await;
    let client = client(&base_url);
    let mut command = submit("exec-1");
    command.input = json!({ "email": "person@example.com", "value": 1 });
    let execution = client.submit(&command).await.expect("submit");
    assert_eq!(execution.input["email"], "[REDACTED]");

    let lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    let step = client
        .commit(
            &lease,
            &StepKey::from("step-1"),
            &StepKind::from("task"),
            &json!({}),
            &json!({ "email": "secret@example.com", "value": 2 }),
        )
        .await
        .expect("commit");
    assert_eq!(step.output["email"], "[REDACTED]");
    assert_eq!(step.output["value"], 2);

    let stored = client
        .get_step(&ExecutionId::from("exec-1"), &StepKey::from("step-1"))
        .await
        .expect("get step")
        .expect("step");
    assert_eq!(stored.output["email"], "[REDACTED]");
    assert_eq!(stored.output["value"], 2);
    handle.abort();
}

#[tokio::test]
async fn run_session_lease_long_polls_when_no_work_exists() {
    let (base_url, handle) = start_server().await;
    let started = Instant::now();
    let response = reqwest::Client::new()
        .post(format!("{base_url}/v1/worker/run-sessions/lease"))
        .header("authorization", "Bearer test-token")
        .header("x-tenant-id", "test-tenant")
        .json(&json!({
            "worker_id": "worker-1",
            "lease_ms": 30_000,
            "wait_ms": 400,
        }))
        .send()
        .await
        .expect("long poll");
    assert_eq!(response.status(), 200);
    assert!(started.elapsed() >= Duration::from_millis(350));
    assert_eq!(
        response.json::<serde_json::Value>().await.expect("json"),
        serde_json::Value::Null
    );
    handle.abort();
}

#[tokio::test]
async fn batch_commit_registration_and_protocol_trace() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    client.submit(&submit("exec-batch")).await.expect("submit");
    let lease = client
        .lease(&WorkerId::from("batch-worker"), 30_000)
        .await
        .expect("lease")
        .expect("work");
    let http = reqwest::Client::new();
    let registration = http
        .post(format!("{base_url}/v1/worker/register"))
        .header("authorization", "Bearer test-token")
        .header("x-tenant-id", "test-tenant")
        .json(&json!({
            "worker_id": "batch-worker",
            "capabilities": ["run-session", "long-poll", "batch-journal"],
        }))
        .send()
        .await
        .expect("register");
    assert_eq!(registration.status(), 200);

    let batch = http
        .post(format!(
            "{base_url}/v1/worker/run-sessions/exec-batch/steps/batch"
        ))
        .header("authorization", "Bearer test-token")
        .header("x-tenant-id", "test-tenant")
        .json(&json!({
            "lease": lease,
            "steps": [
                { "key": "batch-1", "kind": "model", "input": {}, "output": { "value": 1 } },
                { "key": "batch-2", "kind": "tool", "input": {}, "output": { "value": 2 } }
            ]
        }))
        .send()
        .await
        .expect("batch");
    assert_eq!(batch.status(), 200);
    let records: Vec<serde_json::Value> = batch.json().await.expect("records");
    assert_eq!(records.len(), 2);

    client
        .complete(&lease, &json!({ "done": true }))
        .await
        .expect("complete");
    let events = http
        .get(format!("{base_url}/v1/executions/exec-batch/events"))
        .header("authorization", "Bearer test-token")
        .header("x-tenant-id", "test-tenant")
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("events")
        .text()
        .await
        .expect("event text");
    assert_eq!(events.matches("\"type\":\"leased\"").count(), 1);
    assert_eq!(events.matches("\"type\":\"step_committed\"").count(), 2);
    handle.abort();
}

#[tokio::test]
async fn protocol_advertisement_and_registration_negotiation() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);

    let info = client.protocol().await.expect("protocol info");
    assert_eq!(info.supported_versions, vec![1]);
    assert_eq!(info.preferred_version, 1);
    assert_eq!(info.minimum_supported_version, 1);

    // Rust client registration negotiates the current version.
    let registration = client
        .register_worker(
            &WorkerId::from("worker-negotiate"),
            vec!["echo".to_string()],
        )
        .await
        .expect("register_worker");
    assert_eq!(registration.protocol_version, 1);
    assert_eq!(registration.worker_id.as_str(), "worker-negotiate");

    let http = reqwest::Client::new();
    let authed = |req: reqwest::RequestBuilder| {
        req.header("authorization", "Bearer test-token")
            .header("x-tenant-id", "test-tenant")
            .header("content-type", "application/json")
    };

    // Legacy registration without a version assumes current.
    let legacy = authed(http.post(format!("{base_url}/v1/worker/register")))
        .json(&json!({ "worker_id": "worker-legacy", "capabilities": [] }))
        .send()
        .await
        .expect("legacy register");
    assert_eq!(legacy.status(), 200);
    let legacy_body: serde_json::Value = legacy.json().await.expect("legacy body");
    assert_eq!(legacy_body["protocol_version"], 1);

    // Future version is rejected with a typed mismatch error.
    let future = authed(http.post(format!("{base_url}/v1/worker/register")))
        .json(&json!({
            "worker_id": "worker-future",
            "capabilities": [],
            "protocol_version": 999
        }))
        .send()
        .await
        .expect("future register");
    assert_eq!(future.status(), 426);
    let future_text = future.text().await.expect("future body");
    assert!(
        future_text.contains("PROTOCOL_MISMATCH"),
        "expected PROTOCOL_MISMATCH in: {future_text}"
    );

    handle.abort();
}

#[tokio::test]
async fn operator_retry_and_purge_lifecycle() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);

    let execution_id = ExecutionId::from("exec-retry-purge");
    client
        .submit(&submit("exec-retry-purge"))
        .await
        .expect("submit");
    let lease = client
        .lease(&WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("work");

    // Terminal failure (non-retryable error), then operator retry.
    let failed = client
        .fail(
            &lease,
            &kasitek_execution_contracts::ExecutionError::terminal(
                "BOOM",
                "terminal operator test failure",
            ),
        )
        .await
        .expect("fail");
    assert_eq!(
        failed.status,
        kasitek_execution_contracts::ExecutionStatus::Failed
    );

    let retried = client.retry(&execution_id).await.expect("retry");
    assert_eq!(
        retried.status,
        kasitek_execution_contracts::ExecutionStatus::Ready
    );

    // Purge is rejected while non-terminal.
    let purge_err = client.purge_execution(&execution_id).await;
    assert!(purge_err.is_err(), "purge of ready execution must fail");

    // Lease again (new attempt), commit and complete.
    let lease2 = client
        .lease(&WorkerId::from("worker-2"), 30_000)
        .await
        .expect("lease2")
        .expect("work2");
    assert_ne!(lease2.attempt_id, lease.attempt_id);
    client
        .commit(
            &lease2,
            &StepKey::from("step-after-retry"),
            &StepKind::from("task"),
            &json!({}),
            &json!({ "ok": true }),
        )
        .await
        .expect("commit after retry");
    let completed = client
        .complete(&lease2, &json!({ "done": true }))
        .await
        .expect("complete");
    assert_eq!(
        completed.status,
        kasitek_execution_contracts::ExecutionStatus::Completed
    );

    // Terminal purge removes the execution entirely.
    client
        .purge_execution(&execution_id)
        .await
        .expect("purge terminal");
    assert!(client.get(&execution_id).await.is_err());

    handle.abort();
}

#[tokio::test]
async fn ready_uses_ping_and_run_session_lease_wakes_on_events() {
    let (base_url, handle) = start_server().await;
    let client = client(&base_url);
    let http = reqwest::Client::new();

    // /ready succeeds both empty and after completed rows exist.
    let res = http
        .get(format!("{base_url}/ready"))
        .send()
        .await
        .expect("ready");
    assert_eq!(res.status(), reqwest::StatusCode::OK);

    // 1. Wake on submit.
    let lease_url = format!("{base_url}/v1/worker/run-sessions/lease");
    let lease_http = http.clone();
    let lease_task = tokio::spawn(async move {
        let start = Instant::now();
        let resp = lease_http
            .post(&lease_url)
            .bearer_auth("test-token")
            .header("x-tenant-id", "test-tenant")
            .json(&json!({
                "worker_id": "w-notify",
                "lease_ms": 5000,
                "wait_ms": 5000
            }))
            .send()
            .await
            .expect("lease request");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: Option<kasitek_execution_contracts::Lease> =
            resp.json().await.expect("lease json");
        (body.expect("lease"), start.elapsed())
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let submit_at = Instant::now();
    client
        .submit(&submit("notify-submit"))
        .await
        .expect("submit");
    let (lease, _total) = lease_task.await.expect("join");
    let wake_latency = submit_at.elapsed();
    assert_eq!(lease.execution_id, ExecutionId::from("notify-submit"));
    assert!(
        wake_latency < Duration::from_millis(150),
        "expected fast wakeup on submit, got {wake_latency:?}"
    );

    // 2. Wake on signal resolving a wait.
    client
        .suspend(
            &lease,
            &StepKey::from("wait-sig"),
            &WaitKind::Signal {
                name: "go".to_owned(),
            },
        )
        .await
        .expect("suspend signal");

    let lease_url2 = format!("{base_url}/v1/worker/run-sessions/lease");
    let lease_http2 = http.clone();
    let lease_task2 = tokio::spawn(async move {
        let resp = lease_http2
            .post(&lease_url2)
            .bearer_auth("test-token")
            .header("x-tenant-id", "test-tenant")
            .json(&json!({
                "worker_id": "w-notify",
                "lease_ms": 5000,
                "wait_ms": 5000
            }))
            .send()
            .await
            .expect("lease request");
        resp.json::<Option<kasitek_execution_contracts::Lease>>()
            .await
            .expect("lease json")
            .expect("lease after signal")
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let signal_at = Instant::now();
    client
        .signal(
            &ExecutionId::from("notify-submit"),
            "go",
            json!({ "ok": true }),
        )
        .await
        .expect("signal");
    let lease2 = lease_task2.await.expect("join");
    let signal_wake = signal_at.elapsed();
    assert_eq!(lease2.execution_id, ExecutionId::from("notify-submit"));
    assert!(
        signal_wake < Duration::from_millis(150),
        "expected fast wakeup on signal, got {signal_wake:?}"
    );

    // 3. Wake on admin_tick firing a timer.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64;
    client
        .suspend(
            &lease2,
            &StepKey::from("wait-timer"),
            &WaitKind::Timer {
                deadline: kasitek_execution_contracts::Timestamp::from_millis(
                    now_ms.saturating_sub(1),
                ),
            },
        )
        .await
        .expect("suspend timer");

    let lease_url3 = format!("{base_url}/v1/worker/run-sessions/lease");
    let lease_http3 = http.clone();
    let lease_task3 = tokio::spawn(async move {
        let resp = lease_http3
            .post(&lease_url3)
            .bearer_auth("test-token")
            .header("x-tenant-id", "test-tenant")
            .json(&json!({
                "worker_id": "w-notify",
                "lease_ms": 5000,
                "wait_ms": 5000
            }))
            .send()
            .await
            .expect("lease request");
        resp.json::<Option<kasitek_execution_contracts::Lease>>()
            .await
            .expect("lease json")
            .expect("lease after tick")
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let tick_at = Instant::now();
    client.tick().await.expect("tick");
    let lease3 = lease_task3.await.expect("join");
    let tick_wake = tick_at.elapsed();
    assert_eq!(lease3.execution_id, ExecutionId::from("notify-submit"));
    assert!(
        tick_wake < Duration::from_millis(150),
        "expected fast wakeup on tick, got {tick_wake:?}"
    );

    client
        .complete(&lease3, &json!({}))
        .await
        .expect("complete");
    let res2 = http
        .get(format!("{base_url}/ready"))
        .send()
        .await
        .expect("ready after complete");
    assert_eq!(res2.status(), reqwest::StatusCode::OK);

    handle.abort();
}

#[tokio::test]
async fn built_in_ticker_advances_timers_without_admin_tick() {
    let (base_url, handle) = start_server_with(ServerConfig {
        auth_token: Some("test-token".to_owned()),
        tenant_id: "test-tenant".to_owned(),
        tick_interval_ms: 50,
        ..ServerConfig::default()
    })
    .await;
    let client = client(&base_url);

    let id = ExecutionId::from("auto-tick-1");
    client.submit(&submit("auto-tick-1")).await.expect("submit");
    let lease = client
        .lease(&WorkerId::from("worker-1"), 5_000)
        .await
        .expect("lease")
        .expect("work");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64;
    client
        .suspend(
            &lease,
            &StepKey::from("short-timer"),
            &WaitKind::Timer {
                deadline: kasitek_execution_contracts::Timestamp::from_millis(now_ms + 80),
            },
        )
        .await
        .expect("suspend timer");

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let exec = client.get(&id).await.expect("get");
        if exec.status == kasitek_execution_contracts::ExecutionStatus::Ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "built-in ticker did not fire timer in time; status={:?}",
            exec.status
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    handle.abort();
}
