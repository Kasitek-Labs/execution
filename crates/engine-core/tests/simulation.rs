use engine_contracts::ExecutionStatus;
use engine_core::Sim;
use serde_json::json;

#[test]
fn crash_before_each_commit_replays_the_missing_step() {
    for crash_before in 0..3 {
        let mut sim = Sim::new();
        let execution = sim.submit("exec-1", "agent", json!({}));
        let steps = ["step-0", "step-1", "step-2"];
        let mut crashed = false;

        loop {
            let lease = sim.lease();
            let mut crashed_this_round = false;
            for (index, key) in steps.iter().enumerate() {
                if sim.get_step(&execution.id, key).is_some() {
                    continue;
                }
                if crash_before == index && !crashed {
                    crashed = true;
                    crashed_this_round = true;
                    sim.crash_worker();
                    sim.clock.advance(1_001);
                    sim.tick();
                    break;
                }
                sim.commit(&lease, key, json!({ "index": index }));
            }
            if crashed_this_round {
                continue;
            }
            let done = sim.complete(&lease, json!({ "done": true }));
            assert_eq!(done.status, ExecutionStatus::Completed);
            assert_eq!(done.steps.len(), steps.len());
            break;
        }
    }
}

#[test]
fn crash_after_each_commit_skips_the_committed_step() {
    for crash_after in 0..3 {
        let mut sim = Sim::new();
        let execution = sim.submit("exec-1", "agent", json!({}));
        let steps = ["step-0", "step-1", "step-2"];
        let mut crashed = false;

        loop {
            let lease = sim.lease();
            let mut crashed_this_round = false;
            for (index, key) in steps.iter().enumerate() {
                if sim.get_step(&execution.id, key).is_some() {
                    continue;
                }
                sim.commit(&lease, key, json!({ "index": index }));
                if crash_after == index && !crashed {
                    crashed = true;
                    crashed_this_round = true;
                    sim.crash_worker();
                    sim.clock.advance(1_001);
                    sim.tick();
                    break;
                }
            }
            if crashed_this_round {
                continue;
            }
            let done = sim.complete(&lease, json!({ "done": true }));
            assert_eq!(done.status, ExecutionStatus::Completed);
            assert_eq!(done.steps.len(), steps.len());
            break;
        }
    }
}

#[test]
fn a_committed_step_is_visible_after_reassignment() {
    let mut sim = Sim::new();
    let execution = sim.submit("exec-1", "agent", json!({}));
    let first = sim.lease();
    let record = sim.commit(&first, "step-0", json!({ "value": 42 }));

    sim.crash_worker();
    sim.clock.advance(1_001);
    sim.tick();
    let _second = sim.lease();

    assert_eq!(sim.get_step(&execution.id, "step-0"), Some(record));
}
