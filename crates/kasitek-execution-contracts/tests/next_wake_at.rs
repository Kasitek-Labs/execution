use kasitek_execution_contracts::{
    Budget, Execution, ExecutionError, ExecutionId, ExecutionStatus, RetryPolicy, SubmitExecution,
    Timestamp, WaitKind, WorkerId, WorkloadRef,
};
use serde_json::json;

fn make_ready(id: &str, now: u64) -> Execution {
    let mut execution = Execution::accept(
        SubmitExecution {
            execution_id: ExecutionId::from(id),
            workload: WorkloadRef::new("agent", "v1").expect("workload"),
            input: json!({ "q": "hi" }),
            idempotency_key: None,
            retry_policy: RetryPolicy {
                max_attempts: Some(3),
                initial_delay_ms: 1_000,
                multiplier: 2,
                max_delay_ms: 10_000,
            },
            budget: Budget::default(),
        },
        Timestamp::from_millis(now),
    )
    .expect("accept");
    execution
        .mark_ready(Timestamp::from_millis(now))
        .expect("ready");
    execution
}

#[test]
fn next_wake_at_matches_lifecycle_states() {
    let mut execution = make_ready("exec-1", 1_000);
    assert_eq!(execution.next_wake_at(), None);

    let lease = execution
        .lease(WorkerId::from("w1"), Timestamp::from_millis(1_000), 5_000)
        .expect("lease");
    assert_eq!(execution.status, ExecutionStatus::Running);
    assert_eq!(
        execution.next_wake_at(),
        Some(Timestamp::from_millis(6_000))
    );

    execution
        .pause(Timestamp::from_millis(1_500))
        .expect("pause");
    assert_eq!(execution.next_wake_at(), None);
    execution
        .resume(Timestamp::from_millis(1_600))
        .expect("resume");
    assert_eq!(execution.next_wake_at(), None);

    let lease2 = execution
        .lease(WorkerId::from("w1"), Timestamp::from_millis(2_000), 1_000)
        .expect("lease2");
    execution
        .fail(
            &lease2,
            ExecutionError::retryable("TEMP", "retry me"),
            Timestamp::from_millis(2_100),
        )
        .expect("retry");
    assert_eq!(execution.status, ExecutionStatus::RetryWaiting);
    assert_eq!(
        execution.next_wake_at(),
        Some(Timestamp::from_millis(4_100))
    );

    // Advance retry to ready, then complete.
    execution.tick(Timestamp::from_millis(4_100)).expect("tick");
    assert_eq!(execution.status, ExecutionStatus::Ready);
    assert_eq!(execution.next_wake_at(), None);

    let lease3 = execution
        .lease(WorkerId::from("w1"), Timestamp::from_millis(4_200), 5_000)
        .expect("lease3");
    let _ = lease;
    execution
        .complete(
            &lease3,
            json!({ "ok": true }),
            Timestamp::from_millis(4_300),
        )
        .expect("complete");
    assert_eq!(execution.status, ExecutionStatus::Completed);
    assert_eq!(execution.next_wake_at(), None);

    // Terminal failure and cancellation also return None.
    let mut failed = make_ready("exec-fail", 1_000);
    let fl = failed
        .lease(WorkerId::from("w1"), Timestamp::from_millis(1_000), 5_000)
        .expect("lease");
    failed
        .fail(
            &fl,
            ExecutionError::terminal("BOOM", "fatal"),
            Timestamp::from_millis(1_100),
        )
        .expect("fail");
    assert_eq!(failed.next_wake_at(), None);

    let mut cancelled = make_ready("exec-cancel", 1_000);
    cancelled
        .cancel("operator", Timestamp::from_millis(1_100))
        .expect("cancel");
    assert_eq!(cancelled.next_wake_at(), None);
}

#[test]
fn next_wake_at_handles_timers_approvals_signals_and_children() {
    // Timer wait.
    let mut timer = make_ready("exec-timer", 1_000);
    let lease = timer
        .lease(WorkerId::from("w1"), Timestamp::from_millis(1_000), 5_000)
        .expect("lease");
    timer
        .suspend(
            &lease,
            kasitek_execution_contracts::StepKey::from("wait-timer"),
            WaitKind::Timer {
                deadline: Timestamp::from_millis(9_000),
            },
            Timestamp::from_millis(1_100),
        )
        .expect("suspend");
    assert_eq!(timer.next_wake_at(), Some(Timestamp::from_millis(9_000)));

    // Approval wait with reminder before escalation.
    let mut approval = make_ready("exec-approval", 1_000);
    let lease = approval
        .lease(WorkerId::from("w1"), Timestamp::from_millis(1_000), 5_000)
        .expect("lease");
    approval
        .suspend(
            &lease,
            kasitek_execution_contracts::StepKey::from("wait-approval"),
            WaitKind::Approval {
                request: json!({ "action": "deploy" }),
                reminder_at: Some(Timestamp::from_millis(3_000)),
                escalate_at: Some(Timestamp::from_millis(7_000)),
                escalation_target: Some("oncall".to_owned()),
            },
            Timestamp::from_millis(1_100),
        )
        .expect("suspend");
    assert_eq!(approval.next_wake_at(), Some(Timestamp::from_millis(3_000)));

    approval
        .tick(Timestamp::from_millis(3_000))
        .expect("reminder");
    assert_eq!(approval.next_wake_at(), Some(Timestamp::from_millis(7_000)));

    approval
        .tick(Timestamp::from_millis(7_000))
        .expect("escalate");
    assert_eq!(approval.next_wake_at(), None);

    // Signal wait without deadline.
    let mut signal = make_ready("exec-signal", 1_000);
    let lease = signal
        .lease(WorkerId::from("w1"), Timestamp::from_millis(1_000), 5_000)
        .expect("lease");
    signal
        .suspend(
            &lease,
            kasitek_execution_contracts::StepKey::from("wait-signal"),
            WaitKind::Signal {
                name: "go".to_owned(),
            },
            Timestamp::from_millis(1_100),
        )
        .expect("suspend");
    assert_eq!(signal.next_wake_at(), None);

    // Child wait without deadline.
    let mut child = make_ready("exec-child-wait", 1_000);
    let lease = child
        .lease(WorkerId::from("w1"), Timestamp::from_millis(1_000), 5_000)
        .expect("lease");
    child
        .suspend(
            &lease,
            kasitek_execution_contracts::StepKey::from("wait-child"),
            WaitKind::Child {
                execution_id: ExecutionId::from("child-1"),
            },
            Timestamp::from_millis(1_100),
        )
        .expect("suspend");
    assert_eq!(child.next_wake_at(), None);
}
