use engine_contracts::{ExecutionStatus, WaitKind, WaitResolution};
use engine_core::Sim;
use serde_json::json;

#[test]
fn denied_approval_is_journaled_and_does_not_complete_the_run() {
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

    sim.resolve(
        &execution.id,
        &wait.id,
        WaitResolution::Denied {
            reason: "not allowed".to_owned(),
        },
    );

    let lease = sim.lease();
    let step = sim
        .get_step(&execution.id, "approval-1")
        .expect("approval step");
    assert_eq!(step.output["decision"], "denied");
    assert_eq!(step.output["reason"], "not allowed");
    let current = sim.get(&execution.id);
    assert_eq!(current.status, ExecutionStatus::Running);
    sim.complete(&lease, json!({ "denied": true }));
}

#[test]
fn signal_resolves_a_current_wait_exactly_once() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();
    let outcome = sim.suspend(
        &lease,
        "signal-1",
        WaitKind::Signal {
            name: "go".to_owned(),
        },
    );
    assert!(matches!(
        outcome,
        engine_contracts::SuspendOutcome::Waiting(_)
    ));

    sim.signal(&execution.id, "go", json!({ "value": 1 }));
    assert_eq!(sim.get(&execution.id).status, ExecutionStatus::Ready);

    let step = sim
        .get_step(&execution.id, "signal-1")
        .expect("signal step");
    assert_eq!(step.output["payload"]["value"], 1);

    let lease = sim.lease();
    sim.complete(&lease, json!({}));
}

#[test]
fn signal_queued_while_running_is_not_lost() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let lease = sim.lease();

    sim.signal(&execution.id, "go", json!({ "value": 2 }));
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
    assert_eq!(step.output["payload"]["value"], 2);
    sim.complete(&lease, json!({}));
}
