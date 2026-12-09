use serde_json::Value;
use std::process::Command;
use tempfile::tempdir;

fn run(db: &std::path::Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_kasitek-execution"))
        .arg("--db")
        .arg(db)
        .args(args)
        .output()
        .expect("run CLI");
    assert!(
        output.status.success(),
        "CLI failed: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("JSON output")
}

#[test]
fn cli_round_trip() {
    let directory = tempdir().expect("tempdir");
    let db = directory.path().join("engine.sqlite");

    let submitted = run(
        &db,
        &[
            "submit",
            "--id",
            "exec-1",
            "--workload",
            "agent",
            "--input",
            r#"{"question":"hi"}"#,
        ],
    );
    assert_eq!(submitted["status"], "ready");

    let lease = run(&db, &["lease", "--worker", "cli-worker"]);
    let execution = lease["execution_id"].as_str().expect("execution id");
    let attempt = lease["attempt_id"].as_str().expect("attempt id");
    let worker = lease["worker_id"].as_str().expect("worker id");
    let fencing = lease["fencing_token"].to_string();
    let expires_at = lease["expires_at"].to_string();

    let committed = run(
        &db,
        &[
            "commit",
            "--execution",
            execution,
            "--attempt",
            attempt,
            "--worker",
            worker,
            "--fencing",
            &fencing,
            "--expires-at",
            &expires_at,
            "--step",
            "step-1",
            "--output",
            r#"{"value":1}"#,
        ],
    );
    assert_eq!(committed["output"]["value"], 1);

    let completed = run(
        &db,
        &[
            "complete",
            "--execution",
            execution,
            "--attempt",
            attempt,
            "--worker",
            worker,
            "--fencing",
            &fencing,
            "--expires-at",
            &expires_at,
            "--output",
            r#"{"done":true}"#,
        ],
    );
    assert_eq!(completed["status"], "completed");

    let status = run(&db, &["status", "exec-1"]);
    assert_eq!(status["status"], "completed");
    assert_eq!(status["result"]["done"], true);

    let events = run(&db, &["events", "exec-1"]);
    let types: Vec<&str> = events
        .as_array()
        .expect("events array")
        .iter()
        .filter_map(|event| event["type"].as_str())
        .collect();
    assert_eq!(
        types,
        vec!["accepted", "ready", "leased", "step_committed", "completed"]
    );
}
