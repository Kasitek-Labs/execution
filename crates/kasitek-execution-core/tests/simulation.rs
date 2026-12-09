use kasitek_execution_contracts::ExecutionStatus;
use kasitek_execution_core::Sim;
use serde_json::json;

#[tokio::test]
async fn crash_before_each_commit_replays_the_missing_step() {
    for crash_before in 0..3 {
        let mut sim = Sim::new();
        let execution = sim.submit("exec-1", "agent", json!({})).await;
        let steps = ["step-0", "step-1", "step-2"];
        let mut crashed = false;

        loop {
            let lease = sim.lease().await;
            let mut crashed_this_round = false;
            for (index, key) in steps.iter().enumerate() {
                if sim.get_step(&execution.id, key).await.is_some() {
                    continue;
                }
                if crash_before == index && !crashed {
                    crashed = true;
                    crashed_this_round = true;
                    sim.crash_worker().await;
                    sim.clock.advance(1_001);
                    sim.tick().await;
                    break;
                }
                sim.commit(&lease, key, json!({ "index": index })).await;
            }
            if crashed_this_round {
                continue;
            }
            let done = sim.complete(&lease, json!({ "done": true })).await;
            assert_eq!(done.status, ExecutionStatus::Completed);
            assert_eq!(done.steps.len(), steps.len());
            break;
        }
    }
}

#[tokio::test]
async fn crash_after_each_commit_skips_the_committed_step() {
    for crash_after in 0..3 {
        let mut sim = Sim::new();
        let execution = sim.submit("exec-1", "agent", json!({})).await;
        let steps = ["step-0", "step-1", "step-2"];
        let mut crashed = false;

        loop {
            let lease = sim.lease().await;
            let mut crashed_this_round = false;
            for (index, key) in steps.iter().enumerate() {
                if sim.get_step(&execution.id, key).await.is_some() {
                    continue;
                }
                sim.commit(&lease, key, json!({ "index": index })).await;
                if crash_after == index && !crashed {
                    crashed = true;
                    crashed_this_round = true;
                    sim.crash_worker().await;
                    sim.clock.advance(1_001);
                    sim.tick().await;
                    break;
                }
            }
            if crashed_this_round {
                continue;
            }
            let done = sim.complete(&lease, json!({ "done": true })).await;
            assert_eq!(done.status, ExecutionStatus::Completed);
            assert_eq!(done.steps.len(), steps.len());
            break;
        }
    }
}

#[tokio::test]
async fn a_committed_step_is_visible_after_reassignment() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({})).await;
    let first = sim.lease().await;
    let record = sim.commit(&first, "step-0", json!({ "value": 42 })).await;

    sim.crash_worker().await;
    sim.clock.advance(1_001);
    sim.tick().await;
    let _second = sim.lease().await;

    assert_eq!(sim.get_step(&execution.id, "step-0").await, Some(record));
}
