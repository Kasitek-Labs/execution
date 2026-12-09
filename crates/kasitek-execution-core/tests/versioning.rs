use kasitek_execution_contracts::{
    ExecutionStatus, StepContract, StepKey, StepKind, WorkloadContract,
};
use kasitek_execution_core::Sim;
use serde_json::json;

fn contract(version: &str, steps: &[(&str, &str)]) -> WorkloadContract {
    WorkloadContract::new(
        "agent",
        version,
        steps
            .iter()
            .map(|(key, kind)| StepContract {
                key: StepKey::from(*key),
                kind: StepKind::from(*kind),
            })
            .collect(),
    )
    .expect("contract")
}

async fn commit_kind(
    sim: &mut Sim,
    lease: &kasitek_execution_contracts::Lease,
    key: &str,
    kind: &str,
) -> kasitek_execution_contracts::StepRecord {
    sim.engine
        .commit_step(
            lease,
            StepKey::from(key),
            StepKind::from(kind),
            json!({}),
            json!({ "ok": true }),
        )
        .await
        .expect("commit")
}

#[tokio::test]
async fn deploy_impact_reports_missing_and_changed_steps() {
    let mut sim = Sim::new();
    sim.engine
        .register_contract(contract("v2", &[("step-a", "model")]))
        .await
        .expect("contract");

    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    commit_kind(&mut sim, &lease, "step-a", "model").await;
    commit_kind(&mut sim, &lease, "step-b", "tool").await;

    let impact = sim
        .engine
        .deploy_impact("agent", "v1", "v2")
        .await
        .expect("impact");
    assert!(impact.target_contract_found);
    assert_eq!(impact.breaking.len(), 1);
    assert_eq!(impact.breaking[0].execution_id, execution.id);
    assert_eq!(
        impact.breaking[0].missing_steps,
        vec![StepKey::from("step-b")]
    );
    assert!(impact.safe.is_empty());
}

#[tokio::test]
async fn compatible_target_is_safe() {
    let mut sim = Sim::new();
    sim.engine
        .register_contract(contract("v2", &[("step-a", "model"), ("step-b", "tool")]))
        .await
        .expect("contract");

    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    commit_kind(&mut sim, &lease, "step-a", "model").await;
    commit_kind(&mut sim, &lease, "step-b", "tool").await;

    let impact = sim
        .engine
        .deploy_impact("agent", "v1", "v2")
        .await
        .expect("impact");
    assert!(impact.breaking.is_empty());
    assert_eq!(impact.safe.len(), 1);
    assert_eq!(impact.safe[0].execution_id, execution.id);
}

#[tokio::test]
async fn paused_execution_can_be_pinned_to_a_new_version() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    sim.commit(&lease, "step-a", json!({})).await;
    sim.engine.pause(&execution.id).await.expect("pause");

    let reassigned = sim
        .engine
        .reassign_version(&execution.id, "v2")
        .await
        .expect("reassign");
    assert_eq!(reassigned.workload.version, "v2");
    assert_eq!(reassigned.status, ExecutionStatus::Ready);
    assert!(reassigned.paused);

    let resumed = sim.engine.resume(&execution.id).await.expect("resume");
    assert!(!resumed.paused);
    let lease = sim.lease().await;
    sim.complete(&lease, json!({})).await;
}

#[tokio::test]
async fn reassign_requires_pause() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let error = sim
        .engine
        .reassign_version(&execution.id, "v2")
        .await
        .expect_err("must pause");
    assert!(matches!(
        error,
        kasitek_execution_contracts::EngineError::Conflict(_)
    ));
}

#[tokio::test]
async fn dynamic_contracts_check_step_kinds() {
    let mut sim = Sim::new();
    let mut dynamic = contract("v2", &[]);
    dynamic.dynamic_keys = true;
    dynamic.allowed_kinds = vec![StepKind::from("model"), StepKind::from("tool")];
    sim.engine
        .register_contract(dynamic)
        .await
        .expect("contract");

    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;
    commit_kind(&mut sim, &lease, "exec-1:t1:model", "model").await;
    commit_kind(&mut sim, &lease, "exec-1:t1:tool", "tool").await;
    let impact = sim
        .engine
        .deploy_impact("agent", "v1", "v2")
        .await
        .expect("impact");
    assert!(impact.breaking.is_empty());
    assert_eq!(impact.safe.len(), 1);

    commit_kind(&mut sim, &lease, "exec-1:t1:approval", "approval").await;
    let impact = sim
        .engine
        .deploy_impact("agent", "v1", "v2")
        .await
        .expect("impact");
    assert_eq!(impact.breaking.len(), 1);
    assert_eq!(
        impact.breaking[0].changed_steps,
        vec![StepKey::from("exec-1:t1:approval")]
    );
    assert_eq!(
        sim.get(&execution.id).await.status,
        ExecutionStatus::Running
    );
}
