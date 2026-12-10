use kasitek_execution_contracts::{ExecutionStatus, Timestamp, WaitKind, WaitResolution};
use kasitek_execution_core::Sim;
use serde_json::json;

#[tokio::test]
async fn denied_approval_is_journaled_and_does_not_complete_the_run() {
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

    sim.resolve(
        &execution.id,
        &wait.id,
        WaitResolution::Denied {
            reason: "not allowed".to_owned(),
        },
    )
    .await;

    let lease = sim.lease().await;
    let step = sim
        .get_step(&execution.id, "approval-1")
        .await
        .expect("approval step");
    assert_eq!(step.output["decision"], "denied");
    assert_eq!(step.output["reason"], "not allowed");
    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::Running
    );
    sim.complete(&lease, json!({ "denied": true })).await;
}

#[tokio::test]
async fn signal_resolves_a_current_wait_exactly_once() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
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
        kasitek_execution_contracts::SuspendOutcome::Waiting(_)
    ));

    sim.signal(&execution.id, "go", json!({ "value": 1 })).await;
    assert_eq!(sim.get(&execution.id).await.status, ExecutionStatus::Ready);

    let step = sim
        .get_step(&execution.id, "signal-1")
        .await
        .expect("signal step");
    assert_eq!(step.output["payload"]["value"], 1);

    let lease = sim.lease().await;
    sim.complete(&lease, json!({})).await;
}

#[tokio::test]
async fn signal_queued_while_running_is_not_lost() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;

    sim.signal(&execution.id, "go", json!({ "value": 2 })).await;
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
    assert_eq!(step.output["payload"]["value"], 2);
    sim.complete(&lease, json!({})).await;
}

#[tokio::test]
async fn approval_reminder_fires_once_and_keeps_waiting() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    let reminder_at = sim.now() + 1_000;
    let outcome = sim
        .suspend(
            &lease,
            "approval-1",
            WaitKind::Approval {
                request: json!({ "tool": "charge" }),
                reminder_at: Some(reminder_at),
                escalate_at: None,
                escalation_target: Some("ops".to_owned()),
            },
        )
        .await;
    let wait = match outcome {
        kasitek_execution_contracts::SuspendOutcome::Waiting(wait) => wait,
        other => panic!("expected waiting, got {other:?}"),
    };

    sim.clock.set(reminder_at);
    let first = sim.tick().await;
    assert!(first.iter().any(|event| matches!(
        event,
        kasitek_execution_contracts::ExecutionEvent::WaitReminder { .. }
    )));
    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::Waiting
    );

    let second = sim.tick().await;
    assert!(!second.iter().any(|event| matches!(
        event,
        kasitek_execution_contracts::ExecutionEvent::WaitReminder { .. }
    )));

    sim.resolve(
        &execution.id,
        &wait.id,
        WaitResolution::Approved {
            data: json!({ "ok": true }),
        },
    )
    .await;
    let lease = sim.lease().await;
    sim.complete(&lease, json!({})).await;
}

#[tokio::test]
async fn approval_escalation_fires_once_after_reminder_and_keeps_waiting() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-escalate", "agent", json!({})).await;
    let lease = sim.lease().await;
    let reminder_at = sim.now() + 1_000;
    let escalate_at = reminder_at + 5_000;
    let outcome = sim
        .suspend(
            &lease,
            "approval-esc",
            WaitKind::Approval {
                request: json!({ "tool": "charge" }),
                reminder_at: Some(reminder_at),
                escalate_at: Some(escalate_at),
                escalation_target: Some("ops-lead".to_owned()),
            },
        )
        .await;
    match outcome {
        kasitek_execution_contracts::SuspendOutcome::Waiting(_) => {}
        other => panic!("expected waiting, got {other:?}"),
    }

    // Before either deadline: nothing fires.
    sim.clock
        .set(Timestamp::from_millis(reminder_at.as_millis() - 1));
    let early = sim.tick().await;
    assert!(!early.iter().any(|e| matches!(
        e,
        kasitek_execution_contracts::ExecutionEvent::WaitReminder { .. }
            | kasitek_execution_contracts::ExecutionEvent::WaitEscalated { .. }
    )));

    // Reminder fires once.
    sim.clock.set(reminder_at);
    let first = sim.tick().await;
    assert_eq!(
        first
            .iter()
            .filter(|e| matches!(
                e,
                kasitek_execution_contracts::ExecutionEvent::WaitReminder { .. }
            ))
            .count(),
        1
    );

    // Escalation fires once at escalate_at, carrying the target.
    sim.clock.set(escalate_at);
    let second = sim.tick().await;
    assert_eq!(
        second
            .iter()
            .filter(|e| matches!(
                e,
                kasitek_execution_contracts::ExecutionEvent::WaitEscalated { .. }
            ))
            .count(),
        1,
        "expected exactly one WaitEscalated, got {second:?}"
    );
    let third = sim.tick().await;
    assert!(!third.iter().any(|e| matches!(
        e,
        kasitek_execution_contracts::ExecutionEvent::WaitEscalated { .. }
    )));

    // Still waiting: escalation never auto-decides.
    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::Waiting
    );
}
