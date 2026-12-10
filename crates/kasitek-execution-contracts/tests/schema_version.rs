use kasitek_execution_contracts::{
    EngineError, Execution, ExecutionId, SubmitExecution, Timestamp, WorkloadRef,
    EXECUTION_SCHEMA_VERSION,
};
use serde_json::json;

fn sample_execution() -> Execution {
    let command = SubmitExecution {
        execution_id: ExecutionId::from("exec-schema-1"),
        workload: WorkloadRef::new("demo", "v1").expect("valid workload"),
        input: json!({"hello": "world"}),
        idempotency_key: Some("schema-key".to_string()),
        retry_policy: Default::default(),
        budget: Default::default(),
    };
    Execution::accept(command, Timestamp::from_millis(1_700_000_000_000)).expect("accept")
}

#[test]
fn new_executions_carry_current_schema_version() {
    assert_eq!(sample_execution().schema_version, EXECUTION_SCHEMA_VERSION);
}

#[test]
fn legacy_records_without_schema_version_migrate_to_current() {
    let mut value = serde_json::to_value(sample_execution()).expect("serialize");
    value
        .as_object_mut()
        .expect("object")
        .remove("schema_version");

    let mut legacy: Execution = serde_json::from_value(value).expect("legacy deserializes");
    assert_eq!(legacy.schema_version, 0);

    legacy.normalize_schema().expect("migrates");
    assert_eq!(legacy.schema_version, EXECUTION_SCHEMA_VERSION);
}

#[test]
fn future_schema_versions_are_rejected() {
    let mut execution = sample_execution();
    execution.schema_version = EXECUTION_SCHEMA_VERSION + 1;
    assert_eq!(
        execution.normalize_schema(),
        Err(EngineError::UnsupportedSchemaVersion(
            EXECUTION_SCHEMA_VERSION + 1
        ))
    );
}
