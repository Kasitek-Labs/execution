//! Core execution domain types and the pure execution state machine.
//!
//! The state machine has no I/O. Stores load an [`Execution`], apply one of the
//! methods below inside their transaction, and persist the result. That keeps
//! the semantics identical across in-memory, SQLite, and PostgreSQL stores.

use crate::errors::EngineError;
use crate::events::ExecutionEvent;
use crate::ids::{AttemptId, ExecutionId, StepKey, WaitId, WorkerId};
use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

/// JSON payload used by steps, waits, and results.
pub type JsonValue = Value;

/// Identifies an immutable workload implementation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkloadRef {
    pub name: String,
    pub version: String,
}

impl WorkloadRef {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Result<Self, EngineError> {
        let name = name.into();
        let version = version.into();
        if name.trim().is_empty() {
            return Err(EngineError::Validation(
                "workload name cannot be empty".into(),
            ));
        }
        if version.trim().is_empty() {
            return Err(EngineError::Validation(
                "workload version cannot be empty".into(),
            ));
        }
        Ok(Self { name, version })
    }
}

impl fmt::Display for WorkloadRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}@{}", self.name, self.version)
    }
}

/// Logical execution states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Accepted,
    Ready,
    Running,
    Waiting,
    RetryWaiting,
    Completed,
    Failed,
    Cancelled,
}

impl ExecutionStatus {
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

impl fmt::Display for ExecutionStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Accepted => "accepted",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::RetryWaiting => "retry_waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        };
        formatter.write_str(value)
    }
}

/// Opaque step kind chosen by the worker. The engine never interprets it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StepKind(String);

impl StepKind {
    pub fn new(value: impl Into<String>) -> Result<Self, EngineError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(EngineError::Validation("step kind cannot be empty".into()));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for StepKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<&str> for StepKind {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for StepKind {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// A worker-reported failure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    #[serde(default)]
    pub details: JsonValue,
}

impl ExecutionError {
    #[must_use]
    pub fn retryable(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: true,
            details: Value::Null,
        }
    }

    #[must_use]
    pub fn terminal(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            details: Value::Null,
        }
    }

    #[must_use]
    pub fn with_details(mut self, details: JsonValue) -> Self {
        self.details = details;
        self
    }
}

/// Retry policy for execution-level worker failures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// `None` means unlimited attempts.
    pub max_attempts: Option<u32>,
    pub initial_delay_ms: u64,
    pub multiplier: u32,
    /// `0` means no cap.
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: Some(5),
            initial_delay_ms: 1_000,
            multiplier: 2,
            max_delay_ms: 60_000,
        }
    }
}

impl RetryPolicy {
    #[must_use]
    pub fn backoff_ms(&self, attempt_number: u32) -> u64 {
        if self.initial_delay_ms == 0 {
            return 0;
        }
        let exponent = attempt_number.saturating_sub(1);
        let mut delay = self.initial_delay_ms;
        let multiplier = u64::from(self.multiplier.max(1));
        for _ in 0..exponent {
            delay = delay.saturating_mul(multiplier);
            if self.max_delay_ms > 0 && delay >= self.max_delay_ms {
                return self.max_delay_ms;
            }
        }
        if self.max_delay_ms > 0 {
            delay.min(self.max_delay_ms)
        } else {
            delay
        }
    }
}

/// Token and cost limits for an execution tree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub max_cost_micros: Option<u64>,
}

impl Budget {
    #[must_use]
    pub fn exceeded(&self, usage: &Usage) -> bool {
        self.max_tokens.is_some_and(|limit| usage.tokens > limit)
            || self
                .max_cost_micros
                .is_some_and(|limit| usage.cost_micros > limit)
    }
}

/// Accumulated usage for one execution.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub cost_micros: u64,
}

/// One worker's ownership of an execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub id: AttemptId,
    pub worker_id: WorkerId,
    pub fencing_token: u64,
    pub started_at: Timestamp,
    pub lease_expires_at: Timestamp,
}

/// A leased execution returned to a worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub execution_id: ExecutionId,
    pub attempt_id: AttemptId,
    pub worker_id: WorkerId,
    pub fencing_token: u64,
    pub expires_at: Timestamp,
}

/// How an attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
    Completed,
    Failed,
    Expired,
    Suspended,
    Paused,
    Cancelled,
}

/// Historical record of one attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub attempt_id: AttemptId,
    pub worker_id: WorkerId,
    pub fencing_token: u64,
    pub started_at: Timestamp,
    pub ended_at: Timestamp,
    pub outcome: AttemptOutcome,
}

/// A committed durable step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    pub key: StepKey,
    pub kind: StepKind,
    pub input: JsonValue,
    pub output: JsonValue,
    pub attempt_id: AttemptId,
    pub fencing_token: u64,
    pub committed_at: Timestamp,
}

/// A step submitted in a batch commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepInput {
    pub key: StepKey,
    pub kind: StepKind,
    pub input: JsonValue,
    pub output: JsonValue,
}

/// Result of committing a step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StepCommitOutcome {
    Committed(StepRecord),
    AlreadyCommitted(StepRecord),
}

/// What an execution is waiting for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaitKind {
    Approval {
        request: JsonValue,
        /// When to nudge the original approver (`WaitReminder` event).
        #[serde(default)]
        reminder_at: Option<Timestamp>,
        /// When to escalate beyond the original approver
        /// (`WaitEscalated` event). Escalation never auto-decides the wait;
        /// it only notifies `escalation_target` (role/group) that the
        /// approval is overdue. The wait stays pending until resolved.
        #[serde(default)]
        escalate_at: Option<Timestamp>,
        #[serde(default)]
        escalation_target: Option<String>,
    },
    Timer {
        deadline: Timestamp,
    },
    Signal {
        name: String,
    },
    Child {
        execution_id: ExecutionId,
    },
}

impl WaitKind {
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Approval { .. } => "approval",
            Self::Timer { .. } => "timer",
            Self::Signal { .. } => "signal",
            Self::Child { .. } => "child",
        }
    }
}

/// A persisted wait created by a suspended attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wait {
    pub id: WaitId,
    pub op_id: StepKey,
    pub kind: WaitKind,
    pub attempt_id: AttemptId,
    pub fencing_token: u64,
    pub created_at: Timestamp,
    #[serde(default)]
    pub reminder_sent: bool,
    #[serde(default)]
    pub escalated: bool,
}

/// Resolution delivered to a wait.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "resolution", rename_all = "snake_case")]
pub enum WaitResolution {
    Approved { data: JsonValue },
    Denied { reason: String },
    Signal { name: String, payload: JsonValue },
    TimerFired { at: Timestamp },
    ChildCompleted { result: JsonValue },
}

impl WaitResolution {
    #[must_use]
    pub fn output(&self) -> JsonValue {
        match self {
            Self::Approved { data } => json!({ "decision": "approved", "data": data }),
            Self::Denied { reason } => json!({ "decision": "denied", "reason": reason }),
            Self::Signal { name, payload } => {
                json!({ "kind": "signal", "name": name, "payload": payload })
            }
            Self::TimerFired { at } => json!({ "kind": "timer", "fired_at": at.as_millis() }),
            Self::ChildCompleted { result } => json!({ "kind": "child", "result": result }),
        }
    }
}

/// The outcome of suspending an attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SuspendOutcome {
    Waiting(Wait),
    Resolved { wait: Wait, step: StepRecord },
}

/// The outcome of delivering a signal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SignalOutcome {
    Resolved(StepRecord),
    Queued,
}

/// The outcome of a retryable or terminal failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailureOutcome {
    RetryScheduled {
        next_attempt_at: Timestamp,
        attempt_number: u32,
    },
    Failed,
}

/// Command to accept a new execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubmitExecution {
    pub execution_id: ExecutionId,
    pub workload: WorkloadRef,
    pub input: JsonValue,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub retry_policy: RetryPolicy,
    #[serde(default)]
    pub budget: Budget,
}

/// Current persisted `Execution` schema version.
///
/// Versioning policy: persisted state carries `schema_version`. Records
/// written before versioning existed deserialize as version 0 and are
/// migrated to the current version on load (`normalize_schema`). Newer
/// versions than this build understands are rejected rather than guessed at.
pub const EXECUTION_SCHEMA_VERSION: u32 = 1;

/// A durable execution and its journal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Execution {
    /// Persisted schema version. Absent in pre-versioning records (= 0).
    #[serde(default)]
    pub schema_version: u32,
    pub id: ExecutionId,
    pub workload: WorkloadRef,
    pub input: JsonValue,
    pub idempotency_key: Option<String>,
    pub status: ExecutionStatus,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub attempt_number: u32,
    pub fencing_token: u64,
    pub wait_seq: u64,
    pub current_attempt: Option<Attempt>,
    pub attempts: Vec<AttemptRecord>,
    pub retry_policy: RetryPolicy,
    pub next_attempt_at: Option<Timestamp>,
    pub last_error: Option<ExecutionError>,
    pub steps: BTreeMap<StepKey, StepRecord>,
    pub wait: Option<Wait>,
    pub pending_signals: BTreeMap<String, VecDeque<JsonValue>>,
    pub result: Option<JsonValue>,
    pub cancel_reason: Option<String>,
    pub paused: bool,
    #[serde(default)]
    pub parent_id: Option<ExecutionId>,
    #[serde(default)]
    pub root_id: Option<ExecutionId>,
    #[serde(default)]
    pub depth: u32,
    #[serde(default)]
    pub budget: Budget,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub budget_exceeded: bool,
    #[serde(default)]
    pub reserved_tokens: u64,
    #[serde(default)]
    pub reserved_cost_micros: u64,
    #[serde(default)]
    pub state: BTreeMap<String, JsonValue>,
}

impl Execution {
    /// Create a new execution in the `accepted` state.
    pub fn accept(command: SubmitExecution, now: Timestamp) -> Result<Self, EngineError> {
        if let Some(key) = command.idempotency_key.as_deref() {
            if key.trim().is_empty() {
                return Err(EngineError::Validation(
                    "idempotency key cannot be empty".into(),
                ));
            }
        }
        Ok(Self {
            schema_version: EXECUTION_SCHEMA_VERSION,
            id: command.execution_id,
            workload: command.workload,
            input: command.input,
            idempotency_key: command.idempotency_key,
            status: ExecutionStatus::Accepted,
            created_at: now,
            updated_at: now,
            attempt_number: 0,
            fencing_token: 0,
            wait_seq: 0,
            current_attempt: None,
            attempts: Vec::new(),
            retry_policy: command.retry_policy,
            budget: command.budget,
            next_attempt_at: None,
            last_error: None,
            steps: BTreeMap::new(),
            wait: None,
            pending_signals: BTreeMap::new(),
            result: None,
            cancel_reason: None,
            paused: false,
            parent_id: None,
            root_id: None,
            depth: 0,
            usage: Usage::default(),
            budget_exceeded: false,
            reserved_tokens: 0,
            reserved_cost_micros: 0,
            state: BTreeMap::new(),
        })
    }

    /// Migrate persisted state to the current schema version.
    ///
    /// Version 0 is the pre-versioning format: every field it carried is
    /// still valid, and fields added since deserialize via `#[serde(default)]`,
    /// so migration is a version bump. Future versions will fill defaults
    /// here step by step (0 -> 1 -> 2 ...).
    pub fn normalize_schema(&mut self) -> Result<(), EngineError> {
        match self.schema_version {
            0 => {
                self.schema_version = EXECUTION_SCHEMA_VERSION;
                Ok(())
            }
            version if version <= EXECUTION_SCHEMA_VERSION => Ok(()),
            version => Err(EngineError::UnsupportedSchemaVersion(version)),
        }
    }

    /// Transition `accepted` to `ready`.
    pub fn mark_ready(&mut self, now: Timestamp) -> Result<ExecutionEvent, EngineError> {
        if self.status != ExecutionStatus::Accepted {
            return Err(EngineError::InvalidTransition(format!(
                "cannot mark {} execution ready",
                self.status
            )));
        }
        self.status = ExecutionStatus::Ready;
        self.updated_at = now;
        Ok(ExecutionEvent::Ready {
            execution_id: self.id.clone(),
            at: now,
        })
    }

    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        self.status.is_terminal()
    }

    /// Earliest timestamp at which [`Self::tick`] can transition this execution.
    ///
    /// Returns `None` for paused, terminal, or indefinitely waiting executions
    /// (such as signal/child waits or approvals with no pending reminder/escalation).
    #[must_use]
    pub fn next_wake_at(&self) -> Option<Timestamp> {
        if self.paused || self.is_terminal() {
            return None;
        }
        let mut next: Option<Timestamp> = None;
        let mut consider = |ts: Timestamp| {
            next = Some(match next {
                Some(current) => current.min(ts),
                None => ts,
            });
        };

        if self.status == ExecutionStatus::Running {
            if let Some(attempt) = &self.current_attempt {
                consider(attempt.lease_expires_at);
            }
        }
        if self.status == ExecutionStatus::RetryWaiting {
            if let Some(next_attempt_at) = self.next_attempt_at {
                consider(next_attempt_at);
            }
        }
        if self.status == ExecutionStatus::Waiting {
            if let Some(wait) = &self.wait {
                match &wait.kind {
                    WaitKind::Timer { deadline } => consider(*deadline),
                    WaitKind::Approval {
                        reminder_at,
                        escalate_at,
                        ..
                    } => {
                        if !wait.reminder_sent {
                            if let Some(at) = reminder_at {
                                consider(*at);
                            }
                        }
                        if !wait.escalated {
                            if let Some(at) = escalate_at {
                                consider(*at);
                            }
                        }
                    }
                    WaitKind::Signal { .. } | WaitKind::Child { .. } => {}
                }
            }
        }
        next
    }

    /// Lease this execution to a worker.
    pub fn lease(
        &mut self,
        worker: WorkerId,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Lease, EngineError> {
        if self.paused {
            return Err(EngineError::Conflict("execution is paused".into()));
        }
        if self.status != ExecutionStatus::Ready {
            return Err(EngineError::InvalidTransition(format!(
                "cannot lease {} execution",
                self.status
            )));
        }
        if lease_ms == 0 {
            return Err(EngineError::Validation(
                "lease duration must be greater than zero".into(),
            ));
        }
        if worker.as_str().trim().is_empty() {
            return Err(EngineError::Validation("worker id cannot be empty".into()));
        }

        self.attempt_number = self.attempt_number.saturating_add(1);
        self.fencing_token = self.fencing_token.saturating_add(1);
        let attempt = Attempt {
            id: AttemptId::from(format!("{}:a{}", self.id, self.attempt_number)),
            worker_id: worker.clone(),
            fencing_token: self.fencing_token,
            started_at: now,
            lease_expires_at: now.saturating_add(lease_ms),
        };
        self.current_attempt = Some(attempt.clone());
        self.status = ExecutionStatus::Running;
        self.updated_at = now;

        Ok(Lease {
            execution_id: self.id.clone(),
            attempt_id: attempt.id,
            worker_id: worker,
            fencing_token: attempt.fencing_token,
            expires_at: attempt.lease_expires_at,
        })
    }

    /// Extend the current lease.
    pub fn heartbeat(
        &mut self,
        lease: &Lease,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Timestamp, EngineError> {
        if lease_ms == 0 {
            return Err(EngineError::Validation(
                "lease duration must be greater than zero".into(),
            ));
        }
        self.ensure_lease(lease, now)?;
        let expires_at = now.saturating_add(lease_ms);
        if let Some(attempt) = self.current_attempt.as_mut() {
            attempt.lease_expires_at = expires_at;
        }
        self.updated_at = now;
        Ok(expires_at)
    }

    /// Commit one durable step. Re-committing the same key is idempotent.
    pub fn commit_step(
        &mut self,
        lease: &Lease,
        key: StepKey,
        kind: StepKind,
        input: JsonValue,
        output: JsonValue,
        now: Timestamp,
    ) -> Result<StepCommitOutcome, EngineError> {
        let attempt = self.ensure_lease(lease, now)?.clone();
        if let Some(existing) = self.steps.get(&key) {
            if existing.kind != kind {
                return Err(EngineError::Conflict(format!(
                    "step {} already committed with kind {}",
                    key, existing.kind
                )));
            }
            return Ok(StepCommitOutcome::AlreadyCommitted(existing.clone()));
        }

        let record = StepRecord {
            key: key.clone(),
            kind,
            input,
            output,
            attempt_id: attempt.id,
            fencing_token: attempt.fencing_token,
            committed_at: now,
        };
        self.steps.insert(key, record.clone());
        self.updated_at = now;
        Ok(StepCommitOutcome::Committed(record))
    }

    /// Complete the execution successfully.
    pub fn complete(
        &mut self,
        lease: &Lease,
        output: JsonValue,
        now: Timestamp,
    ) -> Result<(), EngineError> {
        let attempt = self.ensure_lease(lease, now)?.clone();
        self.status = ExecutionStatus::Completed;
        self.result = Some(output);
        self.updated_at = now;
        self.end_attempt(attempt, AttemptOutcome::Completed, now);
        Ok(())
    }

    /// Fail the current attempt, scheduling a retry when allowed.
    pub fn fail(
        &mut self,
        lease: &Lease,
        error: ExecutionError,
        now: Timestamp,
    ) -> Result<FailureOutcome, EngineError> {
        let attempt = self.ensure_lease(lease, now)?.clone();
        self.end_attempt(attempt, AttemptOutcome::Failed, now);
        self.last_error = Some(error.clone());

        if error.retryable && self.retry_allowed() {
            let delay = self.retry_policy.backoff_ms(self.attempt_number);
            let next_attempt_at = now.saturating_add(delay);
            self.status = ExecutionStatus::RetryWaiting;
            self.next_attempt_at = Some(next_attempt_at);
            Ok(FailureOutcome::RetryScheduled {
                next_attempt_at,
                attempt_number: self.attempt_number,
            })
        } else {
            self.status = ExecutionStatus::Failed;
            Ok(FailureOutcome::Failed)
        }
    }

    /// Suspend the current attempt on a wait.
    pub fn suspend(
        &mut self,
        lease: &Lease,
        op_id: StepKey,
        kind: WaitKind,
        now: Timestamp,
    ) -> Result<SuspendOutcome, EngineError> {
        let attempt = self.ensure_lease(lease, now)?.clone();
        self.end_attempt(attempt.clone(), AttemptOutcome::Suspended, now);
        self.wait_seq = self.wait_seq.saturating_add(1);
        let wait = Wait {
            id: WaitId::from(format!("{}:w{}", self.id, self.wait_seq)),
            op_id,
            kind: kind.clone(),
            attempt_id: attempt.id,
            fencing_token: attempt.fencing_token,
            created_at: now,
            reminder_sent: false,
            escalated: false,
        };
        self.status = ExecutionStatus::Waiting;
        self.updated_at = now;

        if let WaitKind::Signal { name } = &kind {
            if let Some(payload) = self.take_pending_signal(name) {
                let step = self.commit_wait_step(
                    &wait,
                    WaitResolution::Signal {
                        name: name.clone(),
                        payload,
                    },
                    now,
                )?;
                self.wait = None;
                self.status = ExecutionStatus::Ready;
                return Ok(SuspendOutcome::Resolved { wait, step });
            }
        }

        if let WaitKind::Timer { deadline } = kind {
            if deadline <= now {
                let step =
                    self.commit_wait_step(&wait, WaitResolution::TimerFired { at: now }, now)?;
                self.wait = None;
                self.status = ExecutionStatus::Ready;
                return Ok(SuspendOutcome::Resolved { wait, step });
            }
        }

        self.wait = Some(wait.clone());
        Ok(SuspendOutcome::Waiting(wait))
    }

    /// Resolve the current wait and make the execution ready.
    pub fn resolve_wait(
        &mut self,
        wait_id: &WaitId,
        resolution: WaitResolution,
        now: Timestamp,
    ) -> Result<StepRecord, EngineError> {
        if self.status != ExecutionStatus::Waiting {
            return Err(EngineError::InvalidTransition(format!(
                "cannot resolve a wait while {}",
                self.status
            )));
        }
        let wait = self
            .wait
            .clone()
            .ok_or_else(|| EngineError::Conflict("execution has no wait".into()))?;
        if &wait.id != wait_id {
            return Err(EngineError::Conflict(format!(
                "wait {} is not the current wait",
                wait_id
            )));
        }
        let step = self.commit_wait_step(&wait, resolution, now)?;
        self.wait = None;
        self.status = ExecutionStatus::Ready;
        self.updated_at = now;
        Ok(step)
    }

    /// Deliver a signal. It resolves a matching wait or queues for a future one.
    pub fn signal(
        &mut self,
        name: impl Into<String>,
        payload: JsonValue,
        now: Timestamp,
    ) -> Result<SignalOutcome, EngineError> {
        if self.is_terminal() {
            return Err(EngineError::Terminal);
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(EngineError::Validation(
                "signal name cannot be empty".into(),
            ));
        }

        let matching_wait = match (&self.status, &self.wait) {
            (ExecutionStatus::Waiting, Some(wait)) => match &wait.kind {
                WaitKind::Signal { name: wait_name } if wait_name == &name => Some(wait.id.clone()),
                _ => None,
            },
            _ => None,
        };

        if let Some(wait_id) = matching_wait {
            let step =
                self.resolve_wait(&wait_id, WaitResolution::Signal { name, payload }, now)?;
            return Ok(SignalOutcome::Resolved(step));
        }

        self.pending_signals
            .entry(name)
            .or_default()
            .push_back(payload);
        self.updated_at = now;
        Ok(SignalOutcome::Queued)
    }

    /// Request cancellation. Terminal transitions are monotonic.
    pub fn cancel(&mut self, reason: impl Into<String>, now: Timestamp) -> Result<(), EngineError> {
        if self.status == ExecutionStatus::Cancelled {
            return Ok(());
        }
        if self.is_terminal() {
            return Err(EngineError::Terminal);
        }
        if let Some(attempt) = self.current_attempt.take() {
            self.attempts.push(AttemptRecord {
                attempt_id: attempt.id,
                worker_id: attempt.worker_id,
                fencing_token: attempt.fencing_token,
                started_at: attempt.started_at,
                ended_at: now,
                outcome: AttemptOutcome::Cancelled,
            });
        }
        self.status = ExecutionStatus::Cancelled;
        self.cancel_reason = Some(reason.into());
        self.wait = None;
        self.next_attempt_at = None;
        self.updated_at = now;
        Ok(())
    }

    /// Pause leasing. A running attempt is fenced and released.
    pub fn pause(&mut self, now: Timestamp) -> Result<(), EngineError> {
        if self.is_terminal() {
            return Err(EngineError::Terminal);
        }
        if self.paused {
            return Ok(());
        }
        self.paused = true;
        if let Some(attempt) = self.current_attempt.take() {
            self.attempts.push(AttemptRecord {
                attempt_id: attempt.id,
                worker_id: attempt.worker_id,
                fencing_token: attempt.fencing_token,
                started_at: attempt.started_at,
                ended_at: now,
                outcome: AttemptOutcome::Paused,
            });
            self.status = ExecutionStatus::Ready;
        }
        self.updated_at = now;
        Ok(())
    }

    /// Resume a paused execution.
    pub fn resume(&mut self, now: Timestamp) -> Result<(), EngineError> {
        if self.is_terminal() {
            return Err(EngineError::Terminal);
        }
        self.paused = false;
        self.updated_at = now;
        Ok(())
    }

    /// Operator-initiated retry of a terminally failed execution.
    ///
    /// Committed steps stay journaled, so a resumed worker replays them
    /// instead of re-executing. Clears the failure outcome for a fresh lease.
    pub fn retry(&mut self, now: Timestamp) -> Result<(), EngineError> {
        if self.status != ExecutionStatus::Failed {
            return Err(EngineError::InvalidTransition(format!(
                "cannot retry execution in {} status (only failed executions can be retried)",
                self.status
            )));
        }
        self.status = ExecutionStatus::Ready;
        self.paused = false;
        self.result = None;
        self.last_error = None;
        self.current_attempt = None;
        self.next_attempt_at = Some(now);
        self.updated_at = now;
        Ok(())
    }

    /// Advance timers, retries, and expired leases. Returns derived events.
    pub fn tick(&mut self, now: Timestamp) -> Result<Vec<ExecutionEvent>, EngineError> {
        let mut events = Vec::new();
        if self.paused || self.is_terminal() {
            return Ok(events);
        }

        if self.status == ExecutionStatus::Running {
            if let Some(attempt) = self.current_attempt.clone() {
                if attempt.lease_expires_at <= now {
                    self.end_attempt(attempt.clone(), AttemptOutcome::Expired, now);
                    events.push(ExecutionEvent::LeaseExpired {
                        execution_id: self.id.clone(),
                        attempt_id: attempt.id,
                        at: now,
                    });

                    let error = ExecutionError::retryable("LEASE_EXPIRED", "worker lease expired");
                    self.last_error = Some(error.clone());
                    if self.retry_allowed() {
                        let next_attempt_at =
                            now.saturating_add(self.retry_policy.backoff_ms(self.attempt_number));
                        self.status = ExecutionStatus::RetryWaiting;
                        self.next_attempt_at = Some(next_attempt_at);
                        events.push(ExecutionEvent::RetryScheduled {
                            execution_id: self.id.clone(),
                            attempt_number: self.attempt_number,
                            next_attempt_at,
                            error,
                            at: now,
                        });
                    } else {
                        self.status = ExecutionStatus::Failed;
                        events.push(ExecutionEvent::Failed {
                            execution_id: self.id.clone(),
                            error,
                            at: now,
                        });
                    }
                    self.updated_at = now;
                }
            }
        }

        if self.status == ExecutionStatus::RetryWaiting {
            if let Some(next_attempt_at) = self.next_attempt_at {
                if next_attempt_at <= now {
                    self.status = ExecutionStatus::Ready;
                    self.next_attempt_at = None;
                    self.updated_at = now;
                    events.push(ExecutionEvent::Ready {
                        execution_id: self.id.clone(),
                        at: now,
                    });
                }
            }
        }

        if self.status == ExecutionStatus::Waiting {
            if let Some(wait) = self.wait.clone() {
                if let WaitKind::Timer { deadline } = &wait.kind {
                    if *deadline <= now {
                        let step = self.commit_wait_step(
                            &wait,
                            WaitResolution::TimerFired { at: now },
                            now,
                        )?;
                        let op_id = step.key.clone();
                        self.wait = None;
                        self.status = ExecutionStatus::Ready;
                        self.updated_at = now;
                        events.push(ExecutionEvent::WaitResolved {
                            execution_id: self.id.clone(),
                            wait_id: wait.id,
                            op_id,
                            at: now,
                        });
                    }
                }
            }
        }

        if self.status == ExecutionStatus::Waiting {
            if let Some(wait) = &mut self.wait {
                if let WaitKind::Approval {
                    reminder_at: Some(reminder_at),
                    escalation_target,
                    ..
                } = &wait.kind
                {
                    if *reminder_at <= now && !wait.reminder_sent {
                        wait.reminder_sent = true;
                        events.push(ExecutionEvent::WaitReminder {
                            execution_id: self.id.clone(),
                            wait_id: wait.id.clone(),
                            escalation_target: escalation_target.clone(),
                            at: now,
                        });
                        self.updated_at = now;
                    }
                }
                if let WaitKind::Approval {
                    escalate_at: Some(escalate_at),
                    escalation_target,
                    ..
                } = &wait.kind
                {
                    if *escalate_at <= now && !wait.escalated {
                        wait.escalated = true;
                        wait.reminder_sent = true;
                        events.push(ExecutionEvent::WaitEscalated {
                            execution_id: self.id.clone(),
                            wait_id: wait.id.clone(),
                            escalation_target: escalation_target.clone(),
                            at: now,
                        });
                        self.updated_at = now;
                    }
                }
            }
        }

        Ok(events)
    }

    /// Attach this execution as a child of `parent`.
    pub fn attach_parent(
        &mut self,
        parent: &Execution,
        max_depth: u32,
        now: Timestamp,
    ) -> Result<(), EngineError> {
        if parent.is_terminal() {
            return Err(EngineError::Conflict("parent is terminal".into()));
        }
        if self.parent_id.is_some() {
            return Err(EngineError::Conflict(
                "execution already has a parent".into(),
            ));
        }
        let depth = parent.depth.saturating_add(1);
        if depth > max_depth {
            return Err(EngineError::Conflict(format!(
                "maximum execution depth {} exceeded",
                max_depth
            )));
        }
        self.parent_id = Some(parent.id.clone());
        self.root_id = Some(parent.root_id.clone().unwrap_or_else(|| parent.id.clone()));
        self.depth = depth;
        self.budget = parent.budget.clone();
        self.updated_at = now;
        Ok(())
    }

    /// Reserve child budget against this execution's remaining cap.
    pub fn reserve_budget(&mut self, budget: &Budget) -> Result<(), EngineError> {
        let tokens = budget.max_tokens.unwrap_or(0);
        let cost = budget.max_cost_micros.unwrap_or(0);
        if let Some(limit) = self.budget.max_tokens {
            if self
                .usage
                .tokens
                .saturating_add(self.reserved_tokens)
                .saturating_add(tokens)
                > limit
            {
                return Err(EngineError::Conflict(
                    "child budget reservation exceeds parent token budget".into(),
                ));
            }
        }
        if let Some(limit) = self.budget.max_cost_micros {
            if self
                .usage
                .cost_micros
                .saturating_add(self.reserved_cost_micros)
                .saturating_add(cost)
                > limit
            {
                return Err(EngineError::Conflict(
                    "child budget reservation exceeds parent cost budget".into(),
                ));
            }
        }
        self.reserved_tokens = self.reserved_tokens.saturating_add(tokens);
        self.reserved_cost_micros = self.reserved_cost_micros.saturating_add(cost);
        Ok(())
    }

    /// Release a child reservation and roll its usage up to this execution.
    pub fn release_budget(&mut self, budget: &Budget, usage: &Usage) {
        self.reserved_tokens = self
            .reserved_tokens
            .saturating_sub(budget.max_tokens.unwrap_or(0));
        self.reserved_cost_micros = self
            .reserved_cost_micros
            .saturating_sub(budget.max_cost_micros.unwrap_or(0));
        self.usage.tokens = self.usage.tokens.saturating_add(usage.tokens);
        self.usage.cost_micros = self.usage.cost_micros.saturating_add(usage.cost_micros);
        self.budget_exceeded = self.budget.exceeded(&self.usage);
    }

    /// Set the execution budget before or during work.
    pub fn set_budget(&mut self, budget: Budget, now: Timestamp) -> Result<(), EngineError> {
        if self.is_terminal() {
            return Err(EngineError::Terminal);
        }
        self.budget = budget;
        self.budget_exceeded = self.budget.exceeded(&self.usage);
        self.updated_at = now;
        Ok(())
    }

    /// Add usage. Returns true when the budget is exceeded.
    pub fn charge(
        &mut self,
        lease: &Lease,
        tokens: u64,
        cost_micros: u64,
        now: Timestamp,
    ) -> Result<bool, EngineError> {
        self.ensure_lease(lease, now)?;
        self.usage.tokens = self.usage.tokens.saturating_add(tokens);
        self.usage.cost_micros = self.usage.cost_micros.saturating_add(cost_micros);
        self.budget_exceeded = self.budget.exceeded(&self.usage);
        self.updated_at = now;
        Ok(self.budget_exceeded)
    }

    /// Set one keyed state value under the current lease.
    pub fn set_state(
        &mut self,
        lease: &Lease,
        key: impl Into<String>,
        value: JsonValue,
        now: Timestamp,
    ) -> Result<ExecutionEvent, EngineError> {
        self.ensure_lease(lease, now)?;
        let key = key.into();
        if key.trim().is_empty() {
            return Err(EngineError::Validation("state key cannot be empty".into()));
        }
        self.state.insert(key.clone(), value);
        self.updated_at = now;
        Ok(ExecutionEvent::StateChanged {
            execution_id: self.id.clone(),
            key,
            at: now,
        })
    }

    /// Delete one keyed state value under the current lease.
    pub fn delete_state(
        &mut self,
        lease: &Lease,
        key: &str,
        now: Timestamp,
    ) -> Result<ExecutionEvent, EngineError> {
        self.ensure_lease(lease, now)?;
        self.state.remove(key);
        self.updated_at = now;
        Ok(ExecutionEvent::StateDeleted {
            execution_id: self.id.clone(),
            key: key.to_owned(),
            at: now,
        })
    }

    #[must_use]
    pub fn state_value(&self, key: &str) -> Option<&JsonValue> {
        self.state.get(key)
    }

    fn ensure_lease(&self, lease: &Lease, now: Timestamp) -> Result<&Attempt, EngineError> {
        if lease.execution_id != self.id {
            return Err(EngineError::StaleAttempt);
        }
        if self.status != ExecutionStatus::Running {
            return Err(EngineError::InvalidTransition(format!(
                "execution is {}",
                self.status
            )));
        }
        let Some(attempt) = self.current_attempt.as_ref() else {
            return Err(EngineError::StaleAttempt);
        };
        if attempt.id != lease.attempt_id
            || attempt.fencing_token != lease.fencing_token
            || attempt.worker_id != lease.worker_id
        {
            return Err(EngineError::StaleAttempt);
        }
        if attempt.lease_expires_at <= now {
            return Err(EngineError::LeaseExpired);
        }
        Ok(attempt)
    }

    fn retry_allowed(&self) -> bool {
        self.retry_policy
            .max_attempts
            .is_none_or(|max| self.attempt_number < max)
    }

    fn end_attempt(&mut self, attempt: Attempt, outcome: AttemptOutcome, now: Timestamp) {
        self.attempts.push(AttemptRecord {
            attempt_id: attempt.id,
            worker_id: attempt.worker_id,
            fencing_token: attempt.fencing_token,
            started_at: attempt.started_at,
            ended_at: now,
            outcome,
        });
        self.current_attempt = None;
    }

    fn commit_wait_step(
        &mut self,
        wait: &Wait,
        resolution: WaitResolution,
        now: Timestamp,
    ) -> Result<StepRecord, EngineError> {
        if let Some(existing) = self.steps.get(&wait.op_id) {
            return Ok(existing.clone());
        }
        let record = StepRecord {
            key: wait.op_id.clone(),
            kind: StepKind::from("wait"),
            input: json!({
                "wait_id": wait.id.as_str(),
                "kind": wait.kind.label(),
            }),
            output: resolution.output(),
            attempt_id: wait.attempt_id.clone(),
            fencing_token: wait.fencing_token,
            committed_at: now,
        };
        self.steps.insert(wait.op_id.clone(), record.clone());
        self.updated_at = now;
        Ok(record)
    }

    fn take_pending_signal(&mut self, name: &str) -> Option<JsonValue> {
        let (payload, empty) = {
            let queue = self.pending_signals.get_mut(name)?;
            (queue.pop_front(), queue.is_empty())
        };
        if empty {
            self.pending_signals.remove(name);
        }
        payload
    }
}
