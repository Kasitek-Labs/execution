//! Public contracts and the pure execution state machine for
//! `kasitek-execution-engine`.
//!
//! This crate has no I/O. It defines the durable vocabulary used by the engine,
//! stores, server, SDKs, and tests.

pub mod errors;
pub mod events;
pub mod execution;
pub mod ids;
pub mod time;
pub mod workload;

pub use errors::EngineError;
pub use events::ExecutionEvent;
pub use execution::{
    Attempt, AttemptOutcome, AttemptRecord, Budget, Execution, ExecutionError, ExecutionStatus,
    FailureOutcome, JsonValue, Lease, RetryPolicy, SignalOutcome, StepCommitOutcome, StepInput,
    StepKind, StepRecord, SubmitExecution, SuspendOutcome, Usage, Wait, WaitKind, WaitResolution,
    WorkloadRef,
};
pub use ids::{AttemptId, ExecutionId, StepKey, WaitId, WorkerId};
pub use time::Timestamp;
pub use workload::{DeployImpact, ImpactExecution, StepContract, WorkloadContract};
