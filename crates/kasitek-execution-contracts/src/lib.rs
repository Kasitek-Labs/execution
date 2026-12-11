//! Public contracts and the pure execution state machine for
//! KasiTek Execution.
//!
//! This crate has no I/O. It defines the durable vocabulary used by the engine,
//! stores, server, SDKs, and tests.

pub mod errors;
pub mod events;
pub mod execution;
pub mod ids;
pub mod protocol;
pub mod time;
pub mod workload;

pub use errors::EngineError;
pub use events::ExecutionEvent;
pub use execution::{
    Attempt, AttemptOutcome, AttemptRecord, Budget, Execution, ExecutionError, ExecutionStatus,
    FailureOutcome, JsonValue, Lease, RetryPolicy, SignalOutcome, StepCommitOutcome, StepInput,
    StepKind, StepRecord, SubmitExecution, SuspendOutcome, Usage, Wait, WaitKind, WaitResolution,
    WorkloadRef, EXECUTION_SCHEMA_VERSION,
};
pub use ids::{AttemptId, ExecutionId, StepKey, WaitId, WorkerId};
pub use protocol::{
    negotiate_protocol, ProtocolInfo, MIN_SUPPORTED_PROTOCOL_VERSION, PROTOCOL_VERSION,
};
pub use time::Timestamp;
pub use workload::{DeployImpact, ImpactExecution, StepContract, WorkloadContract};
