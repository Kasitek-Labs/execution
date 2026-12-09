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
    let mut engine = Engine::new(store().await, Box::new(clock));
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
    let mut first = Engine::new(first_store, Box::new(clock.clone()));
    let mut second = Engine::new(second_store, Box::new(clock));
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
    let mut engine = Engine::new(store().await, Box::new(clock.clone()));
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
    let mut engine = Engine::new(store().await, Box::new(clock));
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
    let mut store = store().await;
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
