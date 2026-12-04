use engine_contracts::{EngineError, ExecutionStatus, StepKey, StepKind};
use engine_core::Sim;
use serde_json::json;

#[test]
fn stale_attempt_cannot_commit_after_reassignment() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let first = sim.lease();
    assert_eq!(first.fencing_token, 1);
    sim.commit(&first, "step-1", json!({ "value": 1 }));

    sim.crash_worker();
    sim.clock.advance(1_001);
    sim.tick();
    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::Ready);

    let second = sim.lease();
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
        .expect_err("expected error");
    assert_eq!(error, EngineError::StaleAttempt);

    let record = sim.commit(&second, "step-2", json!({ "value": 2 }));
    assert_eq!(record.output, json!({ "value": 2 }));
    sim.complete(&second, json!({ "done": true }));
}

#[test]
fn lease_expiry_is_a_retryable_failure() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let _lease = sim.lease();

    sim.crash_worker();
    let current = sim.get(&execution.id);
    assert_eq!(current.status, ExecutionStatus::RetryWaiting);
    assert_eq!(
        current.last_error.as_ref().map(|error| error.code.as_str()),
        Some("LEASE_EXPIRED")
    );
    assert!(current.current_attempt.is_none());
}

#[test]
fn duplicate_step_commit_returns_the_committed_record() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();

    let first = sim.commit(&lease, "step-1", json!({ "value": 1 }));
    let second = sim.commit(&lease, "step-1", json!({ "value": 999 }));
    assert_eq!(second, first);
    assert_eq!(sim.get(&execution.id).steps.len(), 1);
}

#[test]
fn idempotency_key_returns_the_original_execution() {
    let mut sim = Sim::new();
    let first = sim.submit_with_key("exec-1", "agent", json!({ "x": 1 }), Some("key-1"));
    let second = sim.submit_with_key("exec-2", "agent", json!({ "x": 1 }), Some("key-1"));
    assert_eq!(first.id, second.id);
    assert_eq!(first.input, second.input);
}

#[test]
fn idempotency_key_with_different_input_is_rejected() {
    let mut sim = Sim::new();
    let _first = sim.submit_with_key("exec-1", "agent", json!({ "x": 1 }), Some("key-1"));
    let error = sim
        .engine
        .submit(engine_contracts::SubmitExecution {
            execution_id: engine_contracts::ExecutionId::from("exec-2"),
            workload: engine_contracts::WorkloadRef::new("agent", "v1").expect("workload"),
            input: json!({ "x": 2 }),
            idempotency_key: Some("key-1".to_owned()),
            retry_policy: engine_contracts::RetryPolicy::default(),
        })
        .expect_err("expected error");
    assert_eq!(error, EngineError::IdempotencyConflict);
}
