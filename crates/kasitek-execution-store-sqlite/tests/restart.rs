use kasitek_execution_contracts::{
    EngineError, ExecutionId, ExecutionStatus, Lease, StepContract, StepKey, StepKind,
    SubmitExecution, Timestamp, WorkerId, WorkloadContract, WorkloadRef,
};
use kasitek_execution_core::{Engine, ManualClock, Store};
use kasitek_execution_store_sqlite::SqliteStore;
use serde_json::json;
use tempfile::tempdir;

async fn submit(engine: &Engine<SqliteStore>, id: &str) -> ExecutionId {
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
        let engine = Engine::new(store, Box::new(clock.clone()));
        submit(&engine, "exec-1").await;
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
    let engine = Engine::new(store, Box::new(clock.clone()));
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
    let engine = Engine::new(store, Box::new(clock));
    let id = submit(&engine, "exec-1").await;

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
        let engine = Engine::new(store, Box::new(clock.clone()));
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
    let engine = Engine::new(store, Box::new(clock));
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
    let engine = Engine::new(store, Box::new(clock));
    let id = submit(&engine, "exec-1").await;
    let lease = engine
        .lease(WorkerId::from("worker-1"), 1_000)
        .await
        .expect("lease")
        .expect("ready");
    engine.complete(&lease, json!({})).await.expect("complete");

    let purged = engine
        .store()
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
        let store = SqliteStore::open(&path).expect("store");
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

#[tokio::test]
async fn ping_due_parent_workload_and_event_seq_work() {
    let store = SqliteStore::in_memory().expect("store");
    store.ping().await.expect("ping");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));
    let engine = Engine::new(store, Box::new(clock.clone()));

    let parent_id = submit(&engine, "parent-1").await;
    let lease = engine
        .lease(WorkerId::from("worker-1"), 2_000)
        .await
        .expect("lease")
        .expect("work");

    // Child created via submit_child should be returned by list_by_parent.
    let child = engine
        .submit_child(
            &parent_id,
            SubmitExecution {
                execution_id: ExecutionId::from("child-1"),
                workload: WorkloadRef::new("child", "v1").expect("workload"),
                input: json!({ "step": 1 }),
                idempotency_key: None,
                retry_policy: kasitek_execution_contracts::RetryPolicy::default(),
                budget: kasitek_execution_contracts::Budget::default(),
            },
        )
        .await
        .expect("submit child");
    assert_eq!(child.parent_id, Some(parent_id.clone()));
    let kids = engine.children(&parent_id).await.expect("children");
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].id, child.id);

    // Due query returns nothing before lease expiry, then returns parent-1 after expiry.
    assert!(engine
        .store()
        .list_due_ids(Timestamp::from_millis(2_500), 10)
        .await
        .expect("due")
        .is_empty());
    let due = engine
        .store()
        .list_due_ids(Timestamp::from_millis(3_000), 10)
        .await
        .expect("due");
    assert_eq!(due, vec![parent_id.clone()]);

    // Active workload query finds parent-1 before completion and omits it after.
    let active = engine
        .store()
        .list_active_by_workload("agent", "v1")
        .await
        .expect("active");
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, parent_id);

    // Multi-step commits + heartbeat preserve contiguous event sequence numbers and step integrity.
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
    assert!(engine
        .store()
        .list_active_by_workload("agent", "v1")
        .await
        .expect("active after complete")
        .is_empty());
    assert!(engine
        .store()
        .list_due_ids(Timestamp::from_millis(u64::MAX), 10)
        .await
        .expect("due after complete")
        .is_empty());
    let events = engine.store().events(&parent_id).expect("events");
    // Accepted, Ready, Leased, Heartbeat, 5 steps, Completed = 10 events.
    assert_eq!(events.len(), 10);
}

#[tokio::test]
async fn sqlite_migrates_legacy_schema_and_backfills() {
    let directory = tempdir().expect("tempdir");
    let path = directory.path().join("legacy.sqlite");
    let clock = ManualClock::new(Timestamp::from_millis(1_000));

    let mut legacy = kasitek_execution_contracts::Execution::accept(
        SubmitExecution {
            execution_id: ExecutionId::from("legacy-1"),
            workload: WorkloadRef::new("agent", "v1").expect("workload"),
            input: json!({ "q": "old" }),
            idempotency_key: None,
            retry_policy: kasitek_execution_contracts::RetryPolicy::default(),
            budget: kasitek_execution_contracts::Budget::default(),
        },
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

    {
        let conn = rusqlite::Connection::open(&path).expect("open legacy");
        conn.execute_batch(
            "CREATE TABLE executions (
                id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                workload_name TEXT NOT NULL,
                workload_version TEXT NOT NULL,
                idempotency_key TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                paused INTEGER NOT NULL,
                state_json TEXT NOT NULL
            );
            CREATE TABLE events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                execution_id TEXT NOT NULL,
                sequence INTEGER NOT NULL,
                at INTEGER NOT NULL,
                event_json TEXT NOT NULL,
                UNIQUE (execution_id, sequence)
            );",
        )
        .expect("create legacy schema");
        conn.execute(
            "INSERT INTO executions (id, status, workload_name, workload_version, idempotency_key, created_at, updated_at, paused, state_json)
             VALUES (?1, 'running', 'agent', 'v1', NULL, 1000, 1000, 0, ?2)",
            rusqlite::params!["legacy-1", state_json],
        )
        .expect("insert legacy exec");
        for seq in 1..=3_i64 {
            let ev = serde_json::to_string(&kasitek_execution_contracts::ExecutionEvent::Ready {
                execution_id: ExecutionId::from("legacy-1"),
                at: Timestamp::from_millis(1_000),
            })
            .expect("ev");
            conn.execute(
                "INSERT INTO events (execution_id, sequence, at, event_json) VALUES ('legacy-1', ?1, 1000, ?2)",
                rusqlite::params![seq, ev],
            )
            .expect("insert legacy event");
        }
    }

    let store = SqliteStore::open(&path).expect("migrate legacy");
    let due = store
        .list_due_ids(Timestamp::from_millis(2_000), 10)
        .await
        .expect("due backfilled");
    assert_eq!(due, vec![ExecutionId::from("legacy-1")]);

    let engine = Engine::new(store, Box::new(clock));
    engine
        .heartbeat(&lease, 5_000)
        .await
        .expect("heartbeat after backfill without event seq conflict");
    assert_eq!(
        engine
            .store()
            .events(&ExecutionId::from("legacy-1"))
            .expect("events")
            .len(),
        4
    );
}
