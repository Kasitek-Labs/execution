use engine_contracts::{
    EngineError, ExecutionError, ExecutionStatus, StepKey, StepKind, WaitKind, WaitResolution,
};
use engine_core::Sim;
use serde_json::json;

#[test]
fn submit_lease_commit_and_complete() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({ "question": "hi" }));
    assert_eq!(execution.status, ExecutionStatus::Ready);

    let lease = sim.lease();
    assert_eq!(lease.fencing_token, 1);
    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::Running);

    let step = sim.commit(&lease, "t1:model", json!({ "text": "hello" }));
    assert_eq!(step.output, json!({ "text": "hello" }));

    let done = sim.complete(&lease, json!({ "answer": "hello" }));
    assert_eq!(done.status, ExecutionStatus::Completed);
    assert_eq!(done.result, Some(json!({ "answer": "hello" })));
    assert!(done.current_attempt.is_none());
}

#[test]
fn events_are_emitted_in_order() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();
    sim.commit(&lease, "step-1", json!({}));
    sim.complete(&lease, json!({}));

    let events = sim.events();
    assert!(matches!(
        events.first(),
        Some(engine_contracts::ExecutionEvent::Accepted { .. })
    ));
    assert!(events
        .iter()
        .any(|event| matches!(event, engine_contracts::ExecutionEvent::Leased { .. })));
    assert!(events.iter().any(|event| matches!(
        event,
        engine_contracts::ExecutionEvent::StepCommitted { .. }
    )));
    assert!(matches!(
        events.last(),
        Some(engine_contracts::ExecutionEvent::Completed { .. })
    ));
    assert!(sim.get(&execution.id).status.is_terminal());
}

#[test]
fn a_second_lease_returns_none_while_running() {
    let mut sim = Sim::new();
    sim.submit("exec-1", "agent", json!({}));
    let _lease = sim.lease();
    assert!(sim.try_lease().is_none());
}

#[test]
fn commit_after_completion_is_rejected() {
    let mut sim = Sim::new();
    sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();
    sim.complete(&lease, json!({}));

    let error = sim
        .engine
        .commit_step(
            &lease,
            StepKey::from("late"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .expect_err("expected error");
    assert!(matches!(error, EngineError::InvalidTransition(_)));
}

#[test]
fn approval_wait_releases_the_worker_and_resumes() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();

    let outcome = sim.suspend(
        &lease,
        "approval-1",
        WaitKind::Approval {
            request: json!({ "tool": "charge" }),
        },
    );
    let wait = match outcome {
        engine_contracts::SuspendOutcome::Waiting(wait) => wait,
        other => panic!("expected waiting, got {other:?}"),
    };

    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::Waiting);
    assert!(
        sim.try_lease().is_none(),
        "waiting must not hold a worker slot"
    );

    sim.resolve(
        &execution.id,
        &wait.id,
        WaitResolution::Approved {
            data: json!({ "ok": true }),
        },
    );

    let lease = sim.lease();
    let step = sim
        .get_step(&execution.id, "approval-1")
        .expect("approval step");
    assert_eq!(step.output["decision"], "approved");
    let done = sim.complete(&lease, json!({}));
    assert_eq!(done.status, ExecutionStatus::Completed);
}

#[test]
fn timer_wakes_at_deadline() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();
    let deadline = sim.now() + 5_000;

    let outcome = sim.suspend(&lease, "sleep-1", WaitKind::Timer { deadline });
    assert!(matches!(
        outcome,
        engine_contracts::SuspendOutcome::Waiting(_)
    ));

    sim.clock.advance(4_999);
    sim.tick();
    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::Waiting);

    sim.clock.advance(1);
    sim.tick();
    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::Ready);

    let lease = sim.lease();
    let step = sim.get_step(&execution.id, "sleep-1").expect("timer step");
    assert_eq!(step.output["kind"], "timer");
    sim.complete(&lease, json!({}));
}

#[test]
fn signal_before_wait_is_queued_and_delivered_once() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();

    sim.signal(&execution.id, "go", json!({ "value": 7 }));
    let outcome = sim.suspend(
        &lease,
        "signal-1",
        WaitKind::Signal {
            name: "go".to_owned(),
        },
    );
    assert!(matches!(
        outcome,
        engine_contracts::SuspendOutcome::Resolved { .. }
    ));

    let lease = sim.lease();
    let step = sim
        .get_step(&execution.id, "signal-1")
        .expect("signal step");
    assert_eq!(step.output["payload"]["value"], 7);
    sim.complete(&lease, json!({}));
}

#[test]
fn retryable_failure_backs_off_then_becomes_ready() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();

    let failed = sim.fail(&lease, ExecutionError::retryable("TRANSIENT", "try again"));
    assert_eq!(failed.status, ExecutionStatus::RetryWaiting);
    let next = failed.next_attempt_at.expect("retry time");

    sim.clock.set(next - 1);
    sim.tick();
    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::RetryWaiting);

    sim.clock.set(next);
    sim.tick();
    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::Ready);

    let lease = sim.lease();
    let failed = sim.fail(&lease, ExecutionError::terminal("FATAL", "stop"));
    assert_eq!(failed.status, ExecutionStatus::Failed);
}

#[test]
fn cancellation_is_monotonic_and_rejects_late_results() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();

    let cancelled = sim.cancel(&execution.id);
    assert_eq!(cancelled.status, ExecutionStatus::Cancelled);

    let error = sim
        .engine
        .commit_step(
            &lease,
            StepKey::from("late"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .expect_err("expected error");
    assert!(matches!(error, EngineError::InvalidTransition(_)));

    let again = sim
        .engine
        .cancel(&execution.id, "again")
        .expect("idempotent cancel");
    assert_eq!(again.status, ExecutionStatus::Cancelled);

    let completed = sim.submit("exec-2", "agent", json!({}));
    let lease = sim.lease();
    sim.complete(&lease, json!({}));
    let error = sim
        .engine
        .cancel(&completed.id, "late")
        .expect_err("terminal execution cannot be cancelled");
    assert!(matches!(error, EngineError::Terminal));
}

#[test]
fn pause_prevents_leasing_and_resume_restores_it() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));

    let paused = sim.engine.pause(&execution.id).expect("pause");
    assert!(paused.paused);
    assert!(sim.try_lease().is_none());

    let resumed = sim.engine.resume(&execution.id).expect("resume");
    assert!(!resumed.paused);
    let lease = sim.lease();
    assert!(lease.fencing_token >= 1);
}
