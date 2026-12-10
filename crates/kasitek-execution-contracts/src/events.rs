//! Durable execution events.
//!
//! Events are the public, append-only narrative of an execution. Stores may
//! persist them, servers may publish them over SSE, and the UI may render them
//! as a timeline. They are derived from committed transitions, never invented
//! by a projection.

use crate::execution::ExecutionError;
use crate::ids::{AttemptId, ExecutionId, StepKey, WaitId, WorkerId};
use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

/// One committed or observed execution transition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExecutionEvent {
    Accepted {
        execution_id: ExecutionId,
        at: Timestamp,
    },
    Ready {
        execution_id: ExecutionId,
        at: Timestamp,
    },
    Leased {
        execution_id: ExecutionId,
        attempt_id: AttemptId,
        worker_id: WorkerId,
        fencing_token: u64,
        expires_at: Timestamp,
        at: Timestamp,
    },
    Heartbeat {
        execution_id: ExecutionId,
        attempt_id: AttemptId,
        expires_at: Timestamp,
        at: Timestamp,
    },
    StepCommitted {
        execution_id: ExecutionId,
        step_key: StepKey,
        attempt_id: AttemptId,
        at: Timestamp,
    },
    WaitSuspended {
        execution_id: ExecutionId,
        wait_id: WaitId,
        op_id: StepKey,
        at: Timestamp,
    },
    WaitResolved {
        execution_id: ExecutionId,
        wait_id: WaitId,
        op_id: StepKey,
        at: Timestamp,
    },
    WaitReminder {
        execution_id: ExecutionId,
        wait_id: WaitId,
        escalation_target: Option<String>,
        at: Timestamp,
    },
    /// An overdue approval wait passed its escalation deadline. Emitted
    /// exactly once per wait; the wait remains pending until resolved.
    WaitEscalated {
        execution_id: ExecutionId,
        wait_id: WaitId,
        escalation_target: Option<String>,
        at: Timestamp,
    },
    SignalQueued {
        execution_id: ExecutionId,
        name: String,
        at: Timestamp,
    },
    SignalDelivered {
        execution_id: ExecutionId,
        name: String,
        op_id: StepKey,
        at: Timestamp,
    },
    RetryScheduled {
        execution_id: ExecutionId,
        attempt_number: u32,
        next_attempt_at: Timestamp,
        error: ExecutionError,
        at: Timestamp,
    },
    LeaseExpired {
        execution_id: ExecutionId,
        attempt_id: AttemptId,
        at: Timestamp,
    },
    Completed {
        execution_id: ExecutionId,
        at: Timestamp,
    },
    Failed {
        execution_id: ExecutionId,
        error: ExecutionError,
        at: Timestamp,
    },
    Cancelled {
        execution_id: ExecutionId,
        reason: String,
        at: Timestamp,
    },
    Paused {
        execution_id: ExecutionId,
        at: Timestamp,
    },
    Resumed {
        execution_id: ExecutionId,
        at: Timestamp,
    },
    VersionReassigned {
        execution_id: ExecutionId,
        from_version: String,
        to_version: String,
        at: Timestamp,
    },
    StateChanged {
        execution_id: ExecutionId,
        key: String,
        at: Timestamp,
    },
    StateDeleted {
        execution_id: ExecutionId,
        key: String,
        at: Timestamp,
    },
    BudgetExceeded {
        execution_id: ExecutionId,
        tokens: u64,
        cost_micros: u64,
        at: Timestamp,
    },
}
