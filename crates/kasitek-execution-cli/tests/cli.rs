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

fn run_raw(db: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kasitek-execution"))
        .arg("--db")
        .arg(db)
        .args(args)
        .output()
        .expect("run CLI")
}

#[test]
fn missing_execution_exits_1_with_json_error_on_stderr() {
    let directory = tempdir().expect("tempdir");
    let db = directory.path().join("engine.sqlite");
    let output = run_raw(&db, &["status", "does-not-exist"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "errors must not pollute stdout");
    let stderr: Value = serde_json::from_slice(&output.stderr).expect("stderr JSON");
    assert_eq!(stderr["error"]["code"], "NOT_FOUND");
}

#[test]
fn invalid_json_argument_exits_2_with_usage_error() {
    let directory = tempdir().expect("tempdir");
    let db = directory.path().join("engine.sqlite");
    let output = run_raw(
        &db,
        &[
            "submit",
            "--id",
            "exec-bad-json",
            "--workload",
            "agent",
            "--input",
            "{not json",
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    let stderr: Value = serde_json::from_slice(&output.stderr).expect("stderr JSON");
    assert_eq!(stderr["error"]["code"], "USAGE");
}

#[test]
fn successful_command_exits_0_with_json_on_stdout() {
    let directory = tempdir().expect("tempdir");
    let db = directory.path().join("engine.sqlite");
    let output = run_raw(&db, &["list"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout: Value = serde_json::from_slice(&output.stdout).expect("stdout JSON");
    assert!(stdout.is_array());
}
