use kasitek_execution_contracts::{EngineError, ExecutionStatus, StepKey, StepKind};
use kasitek_execution_core::Sim;
use serde_json::json;

#[tokio::test]
async fn stale_attempt_cannot_commit_after_reassignment() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let first = sim.lease().await;
    assert_eq!(first.fencing_token, 1);
    sim.commit(&first, "step-1", json!({ "value": 1 })).await;

    sim.crash_worker().await;
    sim.clock.advance(1_001);
    sim.tick().await;
    assert_eq!(sim.get(&execution.id).await.status, ExecutionStatus::Ready);

    let second = sim.lease().await;
    assert!(second.fencing_token > first.fencing_token);

    let error = sim
        .engine
        .commit_step(
            &first,
            StepKey::from("step-2"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .await
        .expect_err("expected error");
    assert_eq!(error, EngineError::StaleAttempt);

    let record = sim.commit(&second, "step-2", json!({ "value": 2 })).await;
    assert_eq!(record.output, json!({ "value": 2 }));
    sim.complete(&second, json!({ "done": true })).await;
}

#[tokio::test]
async fn lease_expiry_is_a_retryable_failure() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let _lease = sim.lease().await;

    sim.crash_worker().await;
    let current = sim.get(&execution.id).await;
    assert_eq!(current.status, ExecutionStatus::RetryWaiting);
    assert_eq!(
        current.last_error.as_ref().map(|error| error.code.as_str()),
        Some("LEASE_EXPIRED")
    );
    assert!(current.current_attempt.is_none());
}

#[tokio::test]
async fn duplicate_step_commit_returns_the_committed_record() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;

    let first = sim.commit(&lease, "step-1", json!({ "value": 1 })).await;
    let second = sim.commit(&lease, "step-1", json!({ "value": 999 })).await;
    assert_eq!(second, first);
    assert_eq!(sim.get(&execution.id).await.steps.len(), 1);
}

#[tokio::test]
async fn idempotency_key_returns_the_original_execution() {
    let mut sim = Sim::new();
    let first = sim
        .submit_with_key("exec-1", "agent", json!({ "x": 1 }), Some("key-1"))
        .await;
    let second = sim
        .submit_with_key("exec-2", "agent", json!({ "x": 1 }), Some("key-1"))
        .await;
    assert_eq!(first.id, second.id);
    assert_eq!(first.input, second.input);
}

#[tokio::test]
async fn idempotency_key_with_different_input_is_rejected() {
    let mut sim = Sim::new();
    let _first = sim
        .submit_with_key("exec-1", "agent", json!({ "x": 1 }), Some("key-1"))
        .await;
    let error = sim
        .engine
        .submit(kasitek_execution_contracts::SubmitExecution {
            execution_id: kasitek_execution_contracts::ExecutionId::from("exec-2"),
            workload: kasitek_execution_contracts::WorkloadRef::new("agent", "v1")
                .expect("workload"),
            input: json!({ "x": 2 }),
            idempotency_key: Some("key-1".to_owned()),
            retry_policy: kasitek_execution_contracts::RetryPolicy::default(),
            budget: kasitek_execution_contracts::Budget::default(),
        })
        .await
        .expect_err("expected error");
    assert_eq!(error, EngineError::IdempotencyConflict);
}
