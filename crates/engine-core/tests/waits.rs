use engine_contracts::{ExecutionStatus, WaitKind, WaitResolution};
use engine_core::Sim;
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
            },
        )
        .await;
    let wait = match outcome {
        engine_contracts::SuspendOutcome::Waiting(wait) => wait,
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
        engine_contracts::SuspendOutcome::Waiting(_)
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
        engine_contracts::SuspendOutcome::Resolved { .. }
    ));

    let lease = sim.lease().await;
    let step = sim
        .get_step(&execution.id, "signal-1")
        .await
        .expect("signal step");
    assert_eq!(step.output["payload"]["value"], 2);
    sim.complete(&lease, json!({})).await;
}
