use kasitek_execution_contracts::{
    Budget, Execution, ExecutionId, ExecutionStatus, RetryPolicy, SubmitExecution, WaitKind,
    WorkloadRef,
};
use kasitek_execution_core::Sim;
use serde_json::json;

fn command(id: &str) -> SubmitExecution {
    SubmitExecution {
        execution_id: ExecutionId::from(id),
        workload: WorkloadRef::new("agent", "v1").expect("workload"),
        input: json!({}),
        idempotency_key: None,
        retry_policy: RetryPolicy::default(),
        budget: kasitek_execution_contracts::Budget::default(),
    }
}

#[tokio::test]
async fn child_tree_records_parent_depth_and_cancels_descendants() {
    let mut sim = Sim::new();
    let parent = sim.submit("parent", "agent", json!({})).await;
    sim.clock.advance(1);
    let child = sim
        .engine
        .submit_child(&parent.id, command("child"))
        .await
        .expect("child");
    assert_eq!(child.parent_id, Some(parent.id.clone()));
    assert_eq!(child.root_id, Some(parent.id.clone()));
    assert_eq!(child.depth, 1);

    let grandchild = sim
        .engine
        .submit_child(&child.id, command("grandchild"))
        .await
        .expect("grandchild");
    assert_eq!(grandchild.depth, 2);
    assert_eq!(grandchild.root_id, Some(parent.id.clone()));

    sim.cancel(&parent.id).await;
    assert_eq!(sim.get(&parent.id).await.status, ExecutionStatus::Cancelled);
    assert_eq!(sim.get(&child.id).await.status, ExecutionStatus::Cancelled);
    assert_eq!(
        sim.get(&grandchild.id).await.status,
        ExecutionStatus::Cancelled
    );
}

#[tokio::test]
async fn child_inherits_parent_budget() {
    let mut sim = Sim::new();
    let parent = sim.submit("parent", "agent", json!({})).await;
    sim.engine
        .set_budget(
            &parent.id,
            Budget {
                max_tokens: Some(100),
                max_cost_micros: Some(50),
            },
        )
        .await
        .expect("budget");
    let child = sim
        .engine
        .submit_child(&parent.id, command("child"))
        .await
        .expect("child");
    assert_eq!(child.budget.max_tokens, Some(100));
    assert_eq!(child.budget.max_cost_micros, Some(50));
}

#[tokio::test]
async fn keyed_state_is_leased_and_durable() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let lease = sim.lease().await;

    sim.engine
        .set_state(&lease, "cart", json!({ "items": 2 }))
        .await
        .expect("set state");
    let state = sim.engine.state(&execution.id).await.expect("state");
    assert_eq!(state["cart"]["items"], 2);

    sim.engine
        .delete_state(&lease, "cart")
        .await
        .expect("delete state");
    let state = sim.engine.state(&execution.id).await.expect("state");
    assert!(state.is_empty());
}

#[tokio::test]
async fn usage_charges_and_crosses_budget() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    sim.engine
        .set_budget(
            &execution.id,
            Budget {
                max_tokens: Some(10),
                max_cost_micros: None,
            },
        )
        .await
        .expect("budget");
    let lease = sim.lease().await;

    let first = sim.engine.charge(&lease, 5, 0).await.expect("charge");
    assert!(!first.budget_exceeded);
    let second = sim.engine.charge(&lease, 6, 0).await.expect("charge");
    assert!(second.budget_exceeded);
    assert_eq!(second.usage.tokens, 11);
}

#[tokio::test]
async fn children_are_listed() {
    let mut sim = Sim::new();
    let parent = sim.submit("parent", "agent", json!({})).await;
    let _child = sim
        .engine
        .submit_child(&parent.id, command("child"))
        .await
        .expect("child");
    let children: Vec<Execution> = sim.engine.children(&parent.id).await.expect("children");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].parent_id, Some(parent.id));
}

#[tokio::test]
async fn child_budget_reservation_is_atomic_and_rolls_up() {
    let mut sim = Sim::new();
    let parent = sim.submit("parent", "agent", json!({})).await;
    sim.engine
        .set_budget(
            &parent.id,
            Budget {
                max_tokens: Some(10),
                max_cost_micros: None,
            },
        )
        .await
        .expect("budget");
    let _child = sim
        .engine
        .submit_child_with_budget(
            &parent.id,
            command("child"),
            Budget {
                max_tokens: Some(6),
                max_cost_micros: None,
            },
        )
        .await
        .expect("reserved child");
    assert_eq!(
        sim.get(&parent.id).await.reserved_tokens,
        6,
        "parent reservation"
    );

    let error = sim
        .engine
        .submit_child_with_budget(
            &parent.id,
            command("child-2"),
            Budget {
                max_tokens: Some(6),
                max_cost_micros: None,
            },
        )
        .await
        .expect_err("over-reservation");
    assert!(matches!(
        error,
        kasitek_execution_contracts::EngineError::Conflict(_)
    ));

    let parent_lease = sim.lease().await;
    sim.complete(&parent_lease, json!({})).await;
    let child_lease = sim.lease().await;
    sim.engine.charge(&child_lease, 4, 0).await.expect("charge");
    sim.complete(&child_lease, json!({})).await;

    let parent = sim.get(&parent.id).await;
    assert_eq!(parent.usage.tokens, 4, "child usage rolls up");
    assert_eq!(parent.reserved_tokens, 0, "reservation released");
}

#[tokio::test]
async fn submit_carries_budget_into_the_execution() {
    let mut sim = Sim::new();
    let mut submit = command("budgeted");
    submit.budget = Budget {
        max_tokens: Some(100),
        max_cost_micros: Some(2_500_000),
    };
    let execution = sim.engine.submit(submit).await.expect("submit");
    assert_eq!(execution.budget.max_tokens, Some(100));
    assert_eq!(execution.budget.max_cost_micros, Some(2_500_000));
}

#[tokio::test]
async fn child_completion_resolves_parent_child_wait() {
    let mut sim = Sim::new();
    let parent = sim.submit("parent", "agent", json!({})).await;
    sim.clock.advance(1);
    let child = sim
        .engine
        .submit_child(&parent.id, command("child"))
        .await
        .expect("child");
    let parent_lease = sim.lease().await;
    let outcome = sim
        .suspend(
            &parent_lease,
            "child-wait",
            WaitKind::Child {
                execution_id: child.id.clone(),
            },
        )
        .await;
    assert!(matches!(
        outcome,
        kasitek_execution_contracts::SuspendOutcome::Waiting(_)
    ));
    assert_eq!(sim.get(&parent.id).await.status, ExecutionStatus::Waiting);

    let child_lease = sim.lease().await;
    sim.commit(&child_lease, "child-step", json!({ "ok": true }))
        .await;
    sim.complete(&child_lease, json!({ "answer": 42 })).await;

    let parent_after = sim.get(&parent.id).await;
    assert_eq!(parent_after.status, ExecutionStatus::Ready);
    let step = sim
        .get_step(&parent.id, "child-wait")
        .await
        .expect("child wait step");
    assert_eq!(step.output["result"]["answer"], 42);

    let parent_lease = sim.lease().await;
    sim.complete(&parent_lease, json!({ "done": true })).await;
}

#[tokio::test]
async fn child_failure_resolves_parent_child_wait() {
    let mut sim = Sim::new();
    let parent = sim.submit("parent", "agent", json!({})).await;
    sim.clock.advance(1);
    let child = sim
        .engine
        .submit_child(&parent.id, command("child"))
        .await
        .expect("child");
    let parent_lease = sim.lease().await;
    let _ = sim
        .suspend(
            &parent_lease,
            "child-wait",
            WaitKind::Child {
                execution_id: child.id.clone(),
            },
        )
        .await;
    let child_lease = sim.lease().await;
    sim.fail(
        &child_lease,
        kasitek_execution_contracts::ExecutionError::terminal("CHILD_FAILED", "child failed"),
    )
    .await;
    let parent = sim.get(&parent.id).await;
    assert_eq!(parent.status, ExecutionStatus::Ready);
    let step = sim
        .get_step(&parent.id, "child-wait")
        .await
        .expect("child wait step");
    assert_eq!(step.output["result"]["status"], "failed");
}

#[tokio::test]
async fn child_depth_and_fan_out_limits_are_enforced() {
    let mut sim = Sim::new();
    let root = sim.submit("root", "agent", json!({})).await;
    let mut current = root.clone();
    for depth in 1..=8 {
        sim.clock.advance(1);
        current = sim
            .engine
            .submit_child(&current.id, command(&format!("depth-{depth}")))
            .await
            .expect("within depth limit");
    }
    sim.clock.advance(1);
    let error = sim
        .engine
        .submit_child(&current.id, command("too-deep"))
        .await
        .expect_err("depth limit");
    assert!(matches!(
        error,
        kasitek_execution_contracts::EngineError::Conflict(_)
    ));

    let wide = sim.submit("wide", "agent", json!({})).await;
    for index in 0..16 {
        sim.clock.advance(1);
        sim.engine
            .submit_child(&wide.id, command(&format!("child-{index}")))
            .await
            .expect("within fan-out limit");
    }
    sim.clock.advance(1);
    let error = sim
        .engine
        .submit_child(&wide.id, command("too-many"))
        .await
        .expect_err("fan-out limit");
    assert!(matches!(
        error,
        kasitek_execution_contracts::EngineError::Conflict(_)
    ));
}

#[tokio::test]
async fn crashed_child_replays_committed_steps() {
    let mut sim = Sim::new();
    let parent = sim.submit("parent", "agent", json!({})).await;
    sim.clock.advance(1);
    let child = sim
        .engine
        .submit_child(&parent.id, command("child"))
        .await
        .expect("child");
    let parent_lease = sim.lease().await;
    let _ = sim
        .suspend(
            &parent_lease,
            "child-wait",
            WaitKind::Child {
                execution_id: child.id.clone(),
            },
        )
        .await;

    let first = sim.lease().await;
    sim.commit(&first, "child-step-1", json!({ "value": 1 }))
        .await;
    sim.crash_worker().await;
    sim.clock.advance(1_001);
    sim.tick().await;

    let second = sim.lease().await;
    assert!(second.fencing_token > first.fencing_token);
    assert!(sim.get_step(&child.id, "child-step-1").await.is_some());
    sim.commit(&second, "child-step-2", json!({ "value": 2 }))
        .await;
    sim.complete(&second, json!({ "answer": 42 })).await;

    let parent = sim.get(&parent.id).await;
    assert_eq!(parent.status, ExecutionStatus::Ready);
    let step = sim
        .get_step(&parent.id, "child-wait")
        .await
        .expect("child wait step");
    assert_eq!(step.output["result"]["answer"], 42);
}
