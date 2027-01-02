use kasitek_execution_contracts::{
    EngineError, ExecutionId, ExecutionStatus, StepContract, StepKey, StepKind, SubmitExecution,
    Timestamp, WorkerId, WorkloadContract, WorkloadRef,
};
use kasitek_execution_core::{Engine, ManualClock, Store};
use kasitek_execution_store_postgres::PgStore;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

static TEST_LOCK: Mutex<()> = Mutex::const_new(());

fn unique(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    format!("{prefix}-{}-{nanos}", std::process::id())
}

async fn store() -> PgStore {
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL");
    let store = PgStore::connect(&url).await.expect("connect postgres");
    store.reset().await.expect("reset postgres");
    store
}

fn submit(id: &str) -> SubmitExecution {
    SubmitExecution {
        execution_id: ExecutionId::from(id),
        workload: WorkloadRef::new("agent", "v1").expect("workload"),
        input: json!({ "question": "hi" }),
        idempotency_key: None,
        retry_policy: kasitek_execution_contracts::RetryPolicy::default(),
        budget: kasitek_execution_contracts::Budget::default(),
    }
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn postgres_round_trip_and_events() {
    let _guard = TEST_LOCK.lock().await;
    let id = unique("exec-pg");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let engine = Engine::new(store().await, Box::new(clock));
    engine.submit(submit(&id)).await.expect("submit");
    let lease = engine
        .lease(WorkerId::from("worker-1"), 30_000)
        .await
        .expect("lease")
        .expect("ready");
    engine
        .commit_step(
            &lease,
            StepKey::from("step-1"),
            StepKind::from("task"),
            json!({}),
            json!({ "value": 1 }),
        )
        .await
        .expect("commit");
    let completed = engine
        .complete(&lease, json!({ "done": true }))
        .await
        .expect("complete");
    assert_eq!(completed.status, ExecutionStatus::Completed);

    let events = engine
        .store()
        .events(&ExecutionId::from(id.as_str()))
        .await
        .expect("events");
    assert_eq!(events.len(), 5);
    let execution = engine
        .get(&ExecutionId::from(id.as_str()))
        .await
        .expect("get");
    assert_eq!(execution.steps.len(), 1);
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn postgres_two_workers_race_for_one_execution() {
    let _guard = TEST_LOCK.lock().await;
    let id = unique("exec-pg-race");
    let first_store = store().await;
    let second_store = first_store.clone();
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let first = Engine::new(first_store, Box::new(clock.clone()));
    let second = Engine::new(second_store, Box::new(clock));
    first.submit(submit(&id)).await.expect("submit");

    let (left, right) = tokio::join!(
        first.lease(WorkerId::from("worker-1"), 30_000),
        second.lease(WorkerId::from("worker-2"), 30_000)
    );
    let left = left.expect("left lease");
    let right = right.expect("right lease");
    assert_eq!(
        usize::from(left.is_some()) + usize::from(right.is_some()),
        1
    );
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn postgres_fences_stale_attempts() {
    let _guard = TEST_LOCK.lock().await;
    let id = unique("exec-pg-fence");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let engine = Engine::new(store().await, Box::new(clock.clone()));
    engine.submit(submit(&id)).await.expect("submit");
    let first = engine
        .lease(WorkerId::from("worker-1"), 1_000)
        .await
        .expect("lease")
        .expect("ready");

    clock.advance(1_001);
    engine.tick().await.expect("expire");
    clock.advance(1_001);
    engine.tick().await.expect("retry");
    let second = engine
        .lease(WorkerId::from("worker-2"), 1_000)
        .await
        .expect("lease")
        .expect("ready");

    let error = engine
        .commit_step(
            &first,
            StepKey::from("late"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .await
        .expect_err("stale commit");
    assert_eq!(error, EngineError::StaleAttempt);

    engine
        .commit_step(
            &second,
            StepKey::from("step-1"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .await
        .expect("commit");
    engine.complete(&second, json!({})).await.expect("complete");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn postgres_idempotency_is_unique() {
    let _guard = TEST_LOCK.lock().await;
    let id = unique("exec-pg-idem");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let engine = Engine::new(store().await, Box::new(clock));
    let mut command = submit(&id);
    command.idempotency_key = Some(unique("key"));
    let first = engine.submit(command.clone()).await.expect("submit");
    let second = engine.submit(command).await.expect("idempotent submit");
    assert_eq!(first.id, second.id);

    let mut conflicting = submit(&unique("exec-pg-other"));
    conflicting.idempotency_key = first.idempotency_key.clone();
    conflicting.input = json!({ "question": "different" });
    let error = engine
        .submit(conflicting)
        .await
        .expect_err("idempotency conflict");
    assert_eq!(error, EngineError::IdempotencyConflict);
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn postgres_contracts_are_persisted() {
    let _guard = TEST_LOCK.lock().await;
    let store = store().await;
    let contract = WorkloadContract::new(
        "agent",
        "v2",
        vec![StepContract {
            key: StepKey::from("step-a"),
            kind: StepKind::from("model"),
        }],
    )
    .expect("contract");
    store.put_contract(contract.clone()).await.expect("put");
    let loaded = store
        .get_contract("agent", "v2")
        .await
        .expect("get")
        .expect("contract");
    assert_eq!(loaded, contract);
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn postgres_ping_due_parent_workload_and_no_step_rewrite() {
    let _guard = TEST_LOCK.lock().await;
    let store = store().await;
    store.ping().await.expect("ping");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let engine = Engine::new(store.clone(), Box::new(clock));

    let parent_id = ExecutionId::from(unique("exec-pg-parent"));
    engine
        .submit(submit(parent_id.as_str()))
        .await
        .expect("submit parent");
    let lease = engine
        .lease(WorkerId::from("worker-1"), 2_000)
        .await
        .expect("lease")
        .expect("work");

    // Child lookup uses indexed parent_id column.
    let child_id = ExecutionId::from(unique("exec-pg-child"));
    engine
        .submit_child(&parent_id, submit(child_id.as_str()))
        .await
        .expect("submit child");
    let children = engine.children(&parent_id).await.expect("children");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].id, child_id);

    // Due query skips future leases and returns expired ones.
    assert!(store
        .list_due_ids(Timestamp::from_millis(2_500), 10)
        .await
        .expect("due before")
        .is_empty());
    assert_eq!(
        store
            .list_due_ids(Timestamp::from_millis(3_000), 10)
            .await
            .expect("due at expiry"),
        vec![parent_id.clone()]
    );

    // Active workload query finds both non-terminal agent@v1 rows.
    let active = store
        .list_active_by_workload("agent", "v1")
        .await
        .expect("active");
    assert_eq!(active.len(), 2);

    // Commit 5 sequential steps + heartbeat, and verify steps are insert-only
    // (no row has ever been updated: xmax stays 0 for every committed step).
    engine.heartbeat(&lease, 5_000).await.expect("heartbeat");
    for idx in 0..5 {
        engine
            .commit_step(
                &lease,
                StepKey::from(format!("step-{idx}")),
                StepKind::from("task"),
                json!({ "i": idx }),
                json!({ "ok": true }),
            )
            .await
            .expect("commit step");
    }
    engine
        .complete(&lease, json!({ "done": true }))
        .await
        .expect("complete");
    let (step_count, step_updated): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*), COUNT(*) FILTER (WHERE xmax::text <> '0') FROM steps")
            .fetch_one(store.pool())
            .await
            .expect("step xmax check");
    assert_eq!(step_count, 5, "expected 5 step rows");
    assert_eq!(
        step_updated, 0,
        "expected 0 updated step rows (no O(S^2) rewrites)"
    );

    // Complete child and verify tick() loads 0 rows when everything is terminal.
    let child_lease = engine
        .lease(WorkerId::from("worker-2"), 5_000)
        .await
        .expect("child lease")
        .expect("child ready");
    engine
        .complete(&child_lease, json!({ "done": true }))
        .await
        .expect("child complete");
    assert!(store
        .list_due_ids(Timestamp::from_millis(u64::MAX), 10)
        .await
        .expect("due empty")
        .is_empty());
    assert!(store
        .list_active_by_workload("agent", "v1")
        .await
        .expect("active empty")
        .is_empty());

    // Confirm the due query can use the partial index idx_executions_due and idle tick emits nothing.
    let mut explain_tx = store.pool().begin().await.expect("explain tx");
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(&mut *explain_tx)
        .await
        .expect("disable seqscan");
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT id FROM executions
         WHERE paused = false AND next_wake_at IS NOT NULL AND next_wake_at <= $1
         ORDER BY next_wake_at ASC, id ASC LIMIT $2",
    )
    .bind(10_000_i64)
    .bind(256_i64)
    .fetch_all(&mut *explain_tx)
    .await
    .expect("explain due query");
    explain_tx.rollback().await.expect("rollback explain");
    let plan_text = plan.join("\n");
    assert!(
        plan_text.contains("idx_executions_due"),
        "expected due query to use idx_executions_due, got:\n{plan_text}"
    );
    let emitted = engine.tick().await.expect("idle tick");
    assert!(emitted.is_empty());
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL"]
async fn postgres_migrates_legacy_schema_and_backfills() {
    let _guard = TEST_LOCK.lock().await;
    let url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL");
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect raw");
    sqlx::raw_sql(
        "DROP TABLE IF EXISTS steps, attempts, waits, signals, events, idempotency_keys, workload_contracts, executions;
         CREATE TABLE executions (
             id TEXT PRIMARY KEY,
             status TEXT NOT NULL,
             workload_name TEXT NOT NULL,
             workload_version TEXT NOT NULL,
             idempotency_key TEXT,
             created_at BIGINT NOT NULL,
             updated_at BIGINT NOT NULL,
             paused BOOLEAN NOT NULL,
             state_json TEXT NOT NULL
         );
         CREATE TABLE events (
             id BIGSERIAL PRIMARY KEY,
             execution_id TEXT NOT NULL,
             sequence BIGINT NOT NULL,
             at BIGINT NOT NULL,
             event_json TEXT NOT NULL,
             UNIQUE (execution_id, sequence)
         );",
    )
    .execute(&pool)
    .await
    .expect("create legacy schema");

    let mut legacy = kasitek_execution_contracts::Execution::accept(
        submit("legacy-pg-1"),
        Timestamp::from_millis(1_000),
    )
    .expect("accept");
    legacy
        .mark_ready(Timestamp::from_millis(1_000))
        .expect("ready");
    let lease = legacy
        .lease(WorkerId::from("w1"), Timestamp::from_millis(1_000), 1_000)
        .expect("lease");
    let state_json = serde_json::to_string(&legacy).expect("serialize");
    sqlx::query(
        "INSERT INTO executions (id, status, workload_name, workload_version, idempotency_key, created_at, updated_at, paused, state_json)
         VALUES ('legacy-pg-1', 'running', 'agent', 'v1', NULL, 1000, 1000, false, $1)",
    )
    .bind(state_json)
    .execute(&pool)
    .await
    .expect("insert legacy exec");
    let ev = serde_json::to_string(&kasitek_execution_contracts::ExecutionEvent::Ready {
        execution_id: ExecutionId::from("legacy-pg-1"),
        at: Timestamp::from_millis(1_000),
    })
    .expect("event");
    for seq in 1..=2_i64 {
        sqlx::query(
            "INSERT INTO events (execution_id, sequence, at, event_json) VALUES ('legacy-pg-1', $1, 1000, $2)",
        )
        .bind(seq)
        .bind(&ev)
        .execute(&pool)
        .await
        .expect("insert legacy event");
    }
    pool.close().await;

    let store = PgStore::connect(&url).await.expect("migrate legacy");
    let due = store
        .list_due_ids(Timestamp::from_millis(2_000), 10)
        .await
        .expect("due backfilled");
    assert_eq!(due, vec![ExecutionId::from("legacy-pg-1")]);

    let engine = Engine::new(
        store.clone(),
        Box::new(ManualClock::new(Timestamp::from_millis(1_000))),
    );
    engine
        .heartbeat(&lease, 5_000)
        .await
        .expect("heartbeat without seq conflict");
    assert_eq!(
        store
            .events(&ExecutionId::from("legacy-pg-1"))
            .await
            .expect("events")
            .len(),
        3
    );
}
