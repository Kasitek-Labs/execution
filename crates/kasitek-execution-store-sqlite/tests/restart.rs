use kasitek_execution_contracts::{
    EngineError, ExecutionId, ExecutionStatus, Lease, StepContract, StepKey, StepKind,
    SubmitExecution, Timestamp, WorkerId, WorkloadContract, WorkloadRef,
};
use kasitek_execution_core::{Engine, ManualClock, Store};
use kasitek_execution_store_sqlite::SqliteStore;
use serde_json::json;
use tempfile::tempdir;

async fn submit(engine: &mut Engine<SqliteStore>, id: &str) -> ExecutionId {
    engine
        .submit(SubmitExecution {
            execution_id: ExecutionId::from(id),
            workload: WorkloadRef::new("agent", "v1").expect("workload"),
            input: json!({ "question": "hi" }),
            idempotency_key: None,
            retry_policy: kasitek_execution_contracts::RetryPolicy::default(),
            budget: kasitek_execution_contracts::Budget::default(),
        })
        .await
        .expect("submit");
    ExecutionId::from(id)
}

#[tokio::test]
async fn committed_steps_and_fencing_survive_restart() {
    let directory = tempdir().expect("tempdir");
    let path = directory.path().join("engine.sqlite");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let id = ExecutionId::from("exec-1");
    let first_lease: Lease;

    {
        let store = SqliteStore::open(&path).expect("open store");
        let mut engine = Engine::new(store, Box::new(clock.clone()));
        submit(&mut engine, "exec-1").await;
        let lease = engine
            .lease(WorkerId::from("worker-1"), 1_000)
            .await
            .expect("lease")
            .expect("ready");
        first_lease = lease.clone();
        let record = engine
            .commit_step(
                &lease,
                StepKey::from("step-1"),
                StepKind::from("task"),
                json!({}),
                json!({ "value": 1 }),
            )
            .await
            .expect("commit");
        assert_eq!(record.output, json!({ "value": 1 }));
        assert_eq!(engine.store().events(&id).expect("events").len(), 4);
    }

    let store = SqliteStore::open(&path).expect("reopen store");
    let mut engine = Engine::new(store, Box::new(clock.clone()));
    let execution = engine.get(&id).await.expect("execution");
    assert_eq!(execution.status, ExecutionStatus::Running);
    assert!(engine
        .get_step(&id, &StepKey::from("step-1"))
        .await
        .expect("get step")
        .is_some());

    clock.advance(1_001);
    engine.tick().await.expect("tick expiry");
    assert_eq!(
        engine.get(&id).await.expect("execution").status,
        ExecutionStatus::RetryWaiting
    );

    clock.advance(1_001);
    engine.tick().await.expect("tick retry");
    let lease = engine
        .lease(WorkerId::from("worker-2"), 1_000)
        .await
        .expect("lease")
        .expect("ready");

    let stale = first_lease;
    let error = engine
        .commit_step(
            &stale,
            StepKey::from("step-2"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .await
        .expect_err("stale commit");
    assert_eq!(error, EngineError::StaleAttempt);

    engine
        .commit_step(
            &lease,
            StepKey::from("step-2"),
            StepKind::from("task"),
            json!({}),
            json!({ "value": 2 }),
        )
        .await
        .expect("commit second step");
    let completed = engine
        .complete(&lease, json!({ "done": true }))
        .await
        .expect("complete");
    assert_eq!(completed.status, ExecutionStatus::Completed);
    assert_eq!(completed.steps.len(), 2);
}

#[tokio::test]
async fn events_are_persisted_with_each_transition() {
    let store = SqliteStore::in_memory().expect("store");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let mut engine = Engine::new(store, Box::new(clock));
    let id = submit(&mut engine, "exec-1").await;

    let lease = engine
        .lease(WorkerId::from("worker-1"), 1_000)
        .await
        .expect("lease")
        .expect("ready");
    engine
        .commit_step(
            &lease,
            StepKey::from("step-1"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .await
        .expect("commit");
    engine.complete(&lease, json!({})).await.expect("complete");

    let events = engine.store().events(&id).expect("events");
    assert_eq!(events.len(), 5);
    assert!(matches!(
        events.first(),
        Some(kasitek_execution_contracts::ExecutionEvent::Accepted { .. })
    ));
    assert!(matches!(
        events.last(),
        Some(kasitek_execution_contracts::ExecutionEvent::Completed { .. })
    ));
}

#[tokio::test]
async fn idempotency_key_survives_restart() {
    let directory = tempdir().expect("tempdir");
    let path = directory.path().join("engine.sqlite");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));

    {
        let store = SqliteStore::open(&path).expect("open store");
        let mut engine = Engine::new(store, Box::new(clock.clone()));
        engine
            .submit(SubmitExecution {
                execution_id: ExecutionId::from("exec-1"),
                workload: WorkloadRef::new("agent", "v1").expect("workload"),
                input: json!({ "question": "hi" }),
                idempotency_key: Some("key-1".to_owned()),
                retry_policy: kasitek_execution_contracts::RetryPolicy::default(),
                budget: kasitek_execution_contracts::Budget::default(),
            })
            .await
            .expect("submit");
    }

    let store = SqliteStore::open(&path).expect("reopen store");
    let mut engine = Engine::new(store, Box::new(clock));
    let execution = engine
        .submit(SubmitExecution {
            execution_id: ExecutionId::from("exec-2"),
            workload: WorkloadRef::new("agent", "v1").expect("workload"),
            input: json!({ "question": "hi" }),
            idempotency_key: Some("key-1".to_owned()),
            retry_policy: kasitek_execution_contracts::RetryPolicy::default(),
            budget: kasitek_execution_contracts::Budget::default(),
        })
        .await
        .expect("idempotent submit");
    assert_eq!(execution.id, ExecutionId::from("exec-1"));
}

#[tokio::test]
async fn purge_removes_terminal_executions_and_events() {
    let store = SqliteStore::in_memory().expect("store");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let mut engine = Engine::new(store, Box::new(clock));
    let id = submit(&mut engine, "exec-1").await;
    let lease = engine
        .lease(WorkerId::from("worker-1"), 1_000)
        .await
        .expect("lease")
        .expect("ready");
    engine.complete(&lease, json!({})).await.expect("complete");

    let purged = engine
        .store_mut()
        .purge_terminal_before(Timestamp::from_millis(u64::MAX))
        .expect("purge");
    assert_eq!(purged, 1);
    assert!(matches!(
        engine.get(&id).await,
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn workload_contracts_survive_restart() {
    let directory = tempdir().expect("tempdir");
    let path = directory.path().join("engine.sqlite");
    let contract = WorkloadContract::new(
        "agent",
        "v2",
        vec![StepContract {
            key: StepKey::from("step-a"),
            kind: StepKind::from("model"),
        }],
    )
    .expect("contract");
    {
        let mut store = SqliteStore::open(&path).expect("store");
        store.put_contract(contract.clone()).await.expect("put");
    }
    let store = SqliteStore::open(&path).expect("reopen");
    let loaded = store
        .get_contract("agent", "v2")
        .await
        .expect("get")
        .expect("contract");
    assert_eq!(loaded, contract);
}
