use kasitek_execution_contracts::{
    EngineError, ExecutionError, ExecutionStatus, StepKey, StepKind, WaitKind, WaitResolution,
};
use kasitek_execution_core::Sim;
use serde_json::json;

#[tokio::test]
async fn submit_lease_commit_and_complete() {
    let mut sim = Sim::new();
    let execution = sim
        .submit("exec-1", "agent", json!({ "question": "hi" }))
        .await;
    assert_eq!(execution.status, ExecutionStatus::Ready);

    let lease = sim.lease().await;
    assert_eq!(lease.fencing_token, 1);
    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::Running
    );

    let step = sim
        .commit(&lease, "t1:model", json!({ "text": "hello" }))
        .await;
    assert_eq!(step.output, json!({ "text": "hello" }));

    let done = sim.complete(&lease, json!({ "answer": "hello" })).await;
    assert_eq!(done.status, ExecutionStatus::Completed);
    assert_eq!(done.result, Some(json!({ "answer": "hello" })));
    assert!(done.current_attempt.is_none());
}

#[tokio::test]
async fn events_are_emitted_in_order() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    sim.commit(&lease, "step-1", json!({})).await;
    sim.complete(&lease, json!({})).await;

    let events = sim.events().await;
    assert!(matches!(
        events.first(),
        Some(kasitek_execution_contracts::ExecutionEvent::Accepted { .. })
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        kasitek_execution_contracts::ExecutionEvent::Leased { .. }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        kasitek_execution_contracts::ExecutionEvent::StepCommitted { .. }
    )));
    assert!(matches!(
        events.last(),
        Some(kasitek_execution_contracts::ExecutionEvent::Completed { .. })
    ));
    assert!(sim.get(&execution.id).await.status.is_terminal());
}

#[tokio::test]
async fn a_second_lease_returns_none_while_running() {
    let mut sim = Sim::new();
    sim.submit("exec-1", "agent", json!({})).await;
    let _lease = sim.lease().await;
    assert!(sim.try_lease().await.is_none());
}

#[tokio::test]
async fn commit_after_completion_is_rejected() {
    let mut sim = Sim::new();
    sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    sim.complete(&lease, json!({})).await;

    let error = sim
        .engine
        .commit_step(
            &lease,
            StepKey::from("late"),
            StepKind::from("task"),
            json!({}),
            json!({}),
        )
        .await
        .expect_err("expected error");
    assert!(matches!(error, EngineError::InvalidTransition(_)));
}

#[tokio::test]
async fn approval_wait_releases_the_worker_and_resumes() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;

    let outcome = sim
        .suspend(
            &lease,
            "approval-1",
            WaitKind::Approval {
                request: json!({ "tool": "charge" }),
                reminder_at: None,
                escalate_at: None,
                escalation_target: None,
            },
        )
        .await;
    let wait = match outcome {
        kasitek_execution_contracts::SuspendOutcome::Waiting(wait) => wait,
        other => panic!("expected waiting, got {other:?}"),
    };

    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::Waiting
    );
    assert!(
        sim.try_lease().await.is_none(),
        "waiting must not hold a worker slot"
    );

    sim.resolve(
        &execution.id,
        &wait.id,
        WaitResolution::Approved {
            data: json!({ "ok": true }),
        },
    )
    .await;

    let lease = sim.lease().await;
    let step = sim
        .get_step(&execution.id, "approval-1")
        .await
        .expect("approval step");
    assert_eq!(step.output["decision"], "approved");
    let done = sim.complete(&lease, json!({})).await;
    assert_eq!(done.status, ExecutionStatus::Completed);
}

#[tokio::test]
async fn timer_wakes_at_deadline() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    let deadline = sim.now() + 5_000;

    let outcome = sim
        .suspend(&lease, "sleep-1", WaitKind::Timer { deadline })
        .await;
    assert!(matches!(
        outcome,
        kasitek_execution_contracts::SuspendOutcome::Waiting(_)
    ));

    sim.clock.advance(4_999);
    sim.tick().await;
    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::Waiting
    );

    sim.clock.advance(1);
    sim.tick().await;
    assert_eq!(sim.get(&execution.id).await.status, ExecutionStatus::Ready);

    let lease = sim.lease().await;
    let step = sim
        .get_step(&execution.id, "sleep-1")
        .await
        .expect("timer step");
    assert_eq!(step.output["kind"], "timer");
    sim.complete(&lease, json!({})).await;
}

#[tokio::test]
async fn signal_before_wait_is_queued_and_delivered_once() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;

    sim.signal(&execution.id, "go", json!({ "value": 7 })).await;
    let outcome = sim
        .suspend(
            &lease,
            "signal-1",
            WaitKind::Signal {
                name: "go".to_owned(),
            },
        )
        .await;
    assert!(matches!(
        outcome,
        kasitek_execution_contracts::SuspendOutcome::Resolved { .. }
    ));

    let lease = sim.lease().await;
    let step = sim
        .get_step(&execution.id, "signal-1")
        .await
        .expect("signal step");
    assert_eq!(step.output["payload"]["value"], 7);
    sim.complete(&lease, json!({})).await;
}

#[tokio::test]
async fn retryable_failure_backs_off_then_becomes_ready() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;

    let failed = sim
        .fail(&lease, ExecutionError::retryable("TRANSIENT", "try again"))
        .await;
    assert_eq!(failed.status, ExecutionStatus::RetryWaiting);
    let next = failed.next_attempt_at.expect("retry time");

    sim.clock.set(next - 1);
    sim.tick().await;
    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::RetryWaiting
    );

    sim.clock.set(next);
    sim.tick().await;
    assert_eq!(sim.get(&execution.id).await.status, ExecutionStatus::Ready);

    let lease = sim.lease().await;
    let failed = sim
        .fail(&lease, ExecutionError::terminal("FATAL", "stop"))
        .await;
    assert_eq!(failed.status, ExecutionStatus::Failed);
}

#[tokio::test]
async fn cancellation_is_monotonic_and_rejects_late_results() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;

    let cancelled = sim.cancel(&execution.id).await;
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
        .await
        .expect_err("expected error");
    assert!(matches!(error, EngineError::InvalidTransition(_)));

    let again = sim
        .engine
        .cancel(&execution.id, "again")
        .await
        .expect("idempotent cancel");
    assert_eq!(again.status, ExecutionStatus::Cancelled);

    let completed = sim.submit("exec-2", "agent", json!({})).await;
    let lease = sim.lease().await;
    sim.complete(&lease, json!({})).await;
    let error = sim
        .engine
        .cancel(&completed.id, "late")
        .await
        .expect_err("terminal execution cannot be cancelled");
    assert!(matches!(error, EngineError::Terminal));
}

#[tokio::test]
async fn pause_prevents_leasing_and_resume_restores_it() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;

    let paused = sim.engine.pause(&execution.id).await.expect("pause");
    assert!(paused.paused);
    assert!(sim.try_lease().await.is_none());

    let resumed = sim.engine.resume(&execution.id).await.expect("resume");
    assert!(!resumed.paused);
    let lease = sim.lease().await;
    assert!(lease.fencing_token >= 1);
}
