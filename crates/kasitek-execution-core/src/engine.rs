//! Engine facade over a [`Store`] and a [`Clock`].

use crate::clock::Clock;
use crate::store::Store;
use kasitek_execution_contracts::{
    Budget, DeployImpact, EngineError, Execution, ExecutionError, ExecutionEvent, ExecutionId,
    FailureOutcome, ImpactExecution, JsonValue, Lease, SignalOutcome, StepCommitOutcome, StepInput,
    StepKey, StepKind, StepRecord, SubmitExecution, SuspendOutcome, Usage, WaitId, WaitKind,
    WaitResolution, WorkerId, WorkloadContract,
};
use std::collections::{BTreeMap, HashSet};

/// Maximum execution-tree depth.
pub const MAX_EXECUTION_DEPTH: u32 = 8;
/// Maximum direct children per execution.
pub const MAX_CHILDREN: usize = 16;

/// Command and query facade used by the CLI, server, and embedded hosts.
pub struct Engine<S: Store> {
    store: S,
    clock: Box<dyn Clock>,
    events: std::sync::Mutex<Vec<ExecutionEvent>>,
}

impl<S: Store> Engine<S> {
    #[must_use]
    pub fn new(store: S, clock: Box<dyn Clock>) -> Self {
        Self {
            store,
            clock,
            events: std::sync::Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn store(&self) -> &S {
        &self.store
    }

    #[must_use]
    pub fn now(&self) -> kasitek_execution_contracts::Timestamp {
        self.clock.now()
    }

    /// Drain events emitted since the last call.
    pub fn take_events(&self) -> Vec<ExecutionEvent> {
        std::mem::take(&mut *self.events.lock().expect("engine events lock poisoned"))
    }

    fn push_events(&self, events: Vec<ExecutionEvent>) {
        self.events
            .lock()
            .expect("engine events lock poisoned")
            .extend(events);
    }

    fn push_event(&self, event: ExecutionEvent) {
        self.events
            .lock()
            .expect("engine events lock poisoned")
            .push(event);
    }

    /// Accept an execution. Idempotency keys return the original execution.
    pub async fn submit(&self, command: SubmitExecution) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        if let Some(key) = command.idempotency_key.as_deref() {
            if let Some(existing_id) = self.store.find_by_idempotency(key).await? {
                let existing = self
                    .store
                    .get(&existing_id)
                    .await?
                    .ok_or_else(|| EngineError::NotFound(existing_id.to_string()))?;
                if existing.workload == command.workload && existing.input == command.input {
                    return Ok(existing);
                }
                return Err(EngineError::IdempotencyConflict);
            }
        }

        let mut execution = Execution::accept(command, now)?;
        let ready_event = execution.mark_ready(now)?;
        let events = vec![
            ExecutionEvent::Accepted {
                execution_id: execution.id.clone(),
                at: now,
            },
            ready_event,
        ];
        self.store.insert(execution.clone(), events.clone()).await?;
        self.push_events(events);
        Ok(execution)
    }

    /// Lease the next ready execution, if any.
    pub async fn lease(
        &self,
        worker: WorkerId,
        lease_ms: u64,
    ) -> Result<Option<Lease>, EngineError> {
        let now = self.clock.now();
        let Some((lease, events)) = self.store.claim_next(&worker, now, lease_ms).await? else {
            return Ok(None);
        };
        self.push_events(events);
        Ok(Some(lease))
    }

    /// Extend a lease.
    pub async fn heartbeat(&self, lease: &Lease, lease_ms: u64) -> Result<Lease, EngineError> {
        let now = self.clock.now();
        let (expires_at, events) = self
            .store
            .update(&lease.execution_id, |execution| {
                let expires_at = execution.heartbeat(lease, now, lease_ms)?;
                let events = vec![ExecutionEvent::Heartbeat {
                    execution_id: lease.execution_id.clone(),
                    attempt_id: lease.attempt_id.clone(),
                    expires_at,
                    at: now,
                }];
                Ok((expires_at, events))
            })
            .await?;
        self.push_events(events);
        Ok(Lease {
            expires_at,
            ..lease.clone()
        })
    }

    pub async fn get(&self, id: &ExecutionId) -> Result<Execution, EngineError> {
        self.store
            .get(id)
            .await?
            .ok_or_else(|| EngineError::NotFound(id.to_string()))
    }

    pub async fn ping(&self) -> Result<(), EngineError> {
        self.store.ping().await
    }

    pub async fn list(&self) -> Result<Vec<Execution>, EngineError> {
        self.store.list().await
    }

    pub async fn get_step(
        &self,
        id: &ExecutionId,
        key: &StepKey,
    ) -> Result<Option<StepRecord>, EngineError> {
        Ok(self.get(id).await?.steps.get(key).cloned())
    }

    /// Commit a durable step. Re-committing the same key returns the original.
    pub async fn commit_step(
        &self,
        lease: &Lease,
        key: StepKey,
        kind: StepKind,
        input: JsonValue,
        output: JsonValue,
    ) -> Result<StepRecord, EngineError> {
        let now = self.clock.now();
        let key_for_event = key.clone();
        let (outcome, events) = self
            .store
            .update(&lease.execution_id, |execution| {
                let outcome = execution.commit_step(lease, key, kind, input, output, now)?;
                let events = match &outcome {
                    StepCommitOutcome::Committed(_) => vec![ExecutionEvent::StepCommitted {
                        execution_id: lease.execution_id.clone(),
                        step_key: key_for_event,
                        attempt_id: lease.attempt_id.clone(),
                        at: now,
                    }],
                    StepCommitOutcome::AlreadyCommitted(_) => Vec::new(),
                };
                Ok((outcome, events))
            })
            .await?;
        self.push_events(events);
        match outcome {
            StepCommitOutcome::Committed(record) | StepCommitOutcome::AlreadyCommitted(record) => {
                Ok(record)
            }
        }
    }

    pub async fn commit_steps(
        &self,
        lease: &Lease,
        steps: Vec<StepInput>,
    ) -> Result<Vec<StepRecord>, EngineError> {
        if steps.is_empty() {
            return Ok(Vec::new());
        }
        let now = self.clock.now();
        let (records, events) = self
            .store
            .update(&lease.execution_id, |execution| {
                let mut records = Vec::with_capacity(steps.len());
                let mut events = Vec::new();
                for step in steps {
                    let key = step.key.clone();
                    let outcome = execution.commit_step(
                        lease,
                        step.key,
                        step.kind,
                        step.input,
                        step.output,
                        now,
                    )?;
                    match outcome {
                        StepCommitOutcome::Committed(record) => {
                            events.push(ExecutionEvent::StepCommitted {
                                execution_id: lease.execution_id.clone(),
                                step_key: key,
                                attempt_id: lease.attempt_id.clone(),
                                at: now,
                            });
                            records.push(record);
                        }
                        StepCommitOutcome::AlreadyCommitted(record) => records.push(record),
                    }
                }
                Ok((records, events))
            })
            .await?;
        self.push_events(events);
        Ok(records)
    }

    pub async fn complete(
        &self,
        lease: &Lease,
        output: JsonValue,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(&lease.execution_id, |execution| {
                execution.complete(lease, output, now)?;
                Ok((
                    (),
                    vec![ExecutionEvent::Completed {
                        execution_id: lease.execution_id.clone(),
                        at: now,
                    }],
                ))
            })
            .await?;
        self.push_events(events);
        let execution = self.get(&lease.execution_id).await?;
        self.release_parent(&execution).await?;
        self.resolve_parent_child_wait(&execution).await?;
        Ok(execution)
    }

    pub async fn fail(
        &self,
        lease: &Lease,
        error: ExecutionError,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let error_for_event = error.clone();
        let (outcome, events) = self
            .store
            .update(&lease.execution_id, |execution| {
                let outcome = execution.fail(lease, error.clone(), now)?;
                let events = match &outcome {
                    FailureOutcome::RetryScheduled {
                        next_attempt_at,
                        attempt_number,
                    } => vec![ExecutionEvent::RetryScheduled {
                        execution_id: lease.execution_id.clone(),
                        attempt_number: *attempt_number,
                        next_attempt_at: *next_attempt_at,
                        error: error_for_event.clone(),
                        at: now,
                    }],
                    FailureOutcome::Failed => vec![ExecutionEvent::Failed {
                        execution_id: lease.execution_id.clone(),
                        error: error_for_event.clone(),
                        at: now,
                    }],
                };
                Ok((outcome, events))
            })
            .await?;
        self.push_events(events);
        let execution = match outcome {
            FailureOutcome::RetryScheduled { .. } | FailureOutcome::Failed => {
                self.get(&lease.execution_id).await?
            }
        };
        self.release_parent(&execution).await?;
        self.resolve_parent_child_wait(&execution).await?;
        Ok(execution)
    }

    pub async fn suspend(
        &self,
        lease: &Lease,
        op_id: StepKey,
        kind: WaitKind,
    ) -> Result<SuspendOutcome, EngineError> {
        let now = self.clock.now();
        let op_id_for_event = op_id.clone();
        let (outcome, events) = self
            .store
            .update(&lease.execution_id, |execution| {
                let outcome = execution.suspend(lease, op_id, kind, now)?;
                let events = match &outcome {
                    SuspendOutcome::Waiting(wait) => vec![ExecutionEvent::WaitSuspended {
                        execution_id: lease.execution_id.clone(),
                        wait_id: wait.id.clone(),
                        op_id: op_id_for_event.clone(),
                        at: now,
                    }],
                    SuspendOutcome::Resolved { wait, step } => vec![
                        ExecutionEvent::WaitSuspended {
                            execution_id: lease.execution_id.clone(),
                            wait_id: wait.id.clone(),
                            op_id: op_id_for_event.clone(),
                            at: now,
                        },
                        ExecutionEvent::WaitResolved {
                            execution_id: lease.execution_id.clone(),
                            wait_id: wait.id.clone(),
                            op_id: step.key.clone(),
                            at: now,
                        },
                    ],
                };
                Ok((outcome, events))
            })
            .await?;
        self.push_events(events);
        Ok(outcome)
    }

    pub async fn resolve_wait(
        &self,
        id: &ExecutionId,
        wait_id: &WaitId,
        resolution: WaitResolution,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(id, |execution| {
                let step = execution.resolve_wait(wait_id, resolution.clone(), now)?;
                let events = vec![ExecutionEvent::WaitResolved {
                    execution_id: id.clone(),
                    wait_id: wait_id.clone(),
                    op_id: step.key.clone(),
                    at: now,
                }];
                Ok((step, events))
            })
            .await?;
        self.push_events(events);
        self.get(id).await
    }

    pub async fn signal(
        &self,
        id: &ExecutionId,
        name: impl Into<String>,
        payload: JsonValue,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let name = name.into();
        let name_for_event = name.clone();
        let (outcome, events) = self
            .store
            .update(id, |execution| {
                let outcome = execution.signal(name.clone(), payload.clone(), now)?;
                let events = match &outcome {
                    SignalOutcome::Resolved(step) => vec![ExecutionEvent::SignalDelivered {
                        execution_id: id.clone(),
                        name: name_for_event.clone(),
                        op_id: step.key.clone(),
                        at: now,
                    }],
                    SignalOutcome::Queued => vec![ExecutionEvent::SignalQueued {
                        execution_id: id.clone(),
                        name: name_for_event.clone(),
                        at: now,
                    }],
                };
                Ok((outcome, events))
            })
            .await?;
        self.push_events(events);
        match outcome {
            SignalOutcome::Resolved(_) | SignalOutcome::Queued => self.get(id).await,
        }
    }

    pub async fn cancel(
        &self,
        id: &ExecutionId,
        reason: impl Into<String>,
    ) -> Result<Execution, EngineError> {
        let reason = reason.into();
        self.cancel_one(id, &reason).await?;

        let mut stack = vec![id.clone()];
        while let Some(parent) = stack.pop() {
            for child in self.children(&parent).await? {
                if child.is_terminal() {
                    continue;
                }
                let child_id = child.id;
                self.cancel_one(&child_id, &reason).await?;
                stack.push(child_id);
            }
        }
        self.get(id).await
    }

    async fn cancel_one(&self, id: &ExecutionId, reason: &str) -> Result<(), EngineError> {
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(id, |execution| {
                execution.cancel(reason.to_owned(), now)?;
                Ok((
                    (),
                    vec![ExecutionEvent::Cancelled {
                        execution_id: id.clone(),
                        reason: reason.to_owned(),
                        at: now,
                    }],
                ))
            })
            .await?;
        self.push_events(events);
        let execution = self.get(id).await?;
        self.release_parent(&execution).await?;
        self.resolve_parent_child_wait(&execution).await?;
        Ok(())
    }

    async fn resolve_parent_child_wait(&self, child: &Execution) -> Result<(), EngineError> {
        let Some(parent_id) = child.parent_id.clone() else {
            return Ok(());
        };
        if !child.status.is_terminal() {
            return Ok(());
        }
        let child_id = child.id.clone();
        let result = match child.status {
            kasitek_execution_contracts::ExecutionStatus::Completed => {
                child.result.clone().unwrap_or(serde_json::Value::Null)
            }
            kasitek_execution_contracts::ExecutionStatus::Failed => serde_json::json!({
                "status": "failed",
                "error": child.last_error,
            }),
            kasitek_execution_contracts::ExecutionStatus::Cancelled => serde_json::json!({
                "status": "cancelled",
                "reason": child.cancel_reason,
            }),
            _ => return Ok(()),
        };
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(&parent_id, |parent| {
                let Some(wait) = parent.wait.clone() else {
                    return Ok(((), Vec::new()));
                };
                let matches_child = matches!(
                    &wait.kind,
                    WaitKind::Child { execution_id } if execution_id == &child_id
                );
                if !matches_child {
                    return Ok(((), Vec::new()));
                }
                let step = parent.resolve_wait(
                    &wait.id,
                    WaitResolution::ChildCompleted {
                        result: result.clone(),
                    },
                    now,
                )?;
                Ok((
                    (),
                    vec![ExecutionEvent::WaitResolved {
                        execution_id: parent.id.clone(),
                        wait_id: wait.id,
                        op_id: step.key,
                        at: now,
                    }],
                ))
            })
            .await?;
        self.push_events(events);
        Ok(())
    }

    async fn release_parent(&self, child: &Execution) -> Result<(), EngineError> {
        let Some(parent_id) = child.parent_id.as_ref() else {
            return Ok(());
        };
        if child.budget.max_tokens.is_none() && child.budget.max_cost_micros.is_none() {
            return Ok(());
        }
        let parent_id = parent_id.clone();
        let budget = child.budget.clone();
        let usage = child.usage.clone();
        self.store
            .update(&parent_id, |parent| {
                parent.release_budget(&budget, &usage);
                Ok(((), Vec::new()))
            })
            .await?;
        Ok(())
    }

    pub async fn pause(&self, id: &ExecutionId) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(id, |execution| {
                execution.pause(now)?;
                Ok((
                    (),
                    vec![ExecutionEvent::Paused {
                        execution_id: id.clone(),
                        at: now,
                    }],
                ))
            })
            .await?;
        self.push_events(events);
        self.get(id).await
    }

    pub async fn resume(&self, id: &ExecutionId) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(id, |execution| {
                execution.resume(now)?;
                Ok((
                    (),
                    vec![ExecutionEvent::Resumed {
                        execution_id: id.clone(),
                        at: now,
                    }],
                ))
            })
            .await?;
        self.push_events(events);
        self.get(id).await
    }

    /// Operator-initiated retry of a terminally failed execution.
    /// Committed steps remain journaled: the next lease replays them.
    pub async fn retry(&self, id: &ExecutionId) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(id, |execution| {
                let error = execution.last_error.clone().unwrap_or_else(|| {
                    ExecutionError::terminal("RETRIED", "operator-initiated retry")
                });
                execution.retry(now)?;
                Ok((
                    (),
                    vec![ExecutionEvent::RetryScheduled {
                        execution_id: id.clone(),
                        attempt_number: execution.attempt_number + 1,
                        next_attempt_at: now,
                        error,
                        at: now,
                    }],
                ))
            })
            .await?;
        self.push_events(events);
        self.get(id).await
    }

    /// Permanently remove a terminal execution and its journal.
    /// Non-terminal executions must be cancelled/completed first.
    pub async fn purge(&self, id: &ExecutionId) -> Result<(), EngineError> {
        let execution = self.get(id).await?;
        if !execution.is_terminal() {
            return Err(EngineError::InvalidTransition(format!(
                "cannot purge execution in {} status (terminal only)",
                execution.status
            )));
        }
        self.store.delete(id).await
    }

    /// Register a workload version's step contract.
    pub async fn register_contract(&self, contract: WorkloadContract) -> Result<(), EngineError> {
        self.store.put_contract(contract).await
    }

    /// Read a workload version's step contract.
    pub async fn get_contract(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, EngineError> {
        self.store.get_contract(workload, version).await
    }

    /// Submit a child execution under `parent_id`.
    pub async fn submit_child(
        &self,
        parent_id: &ExecutionId,
        command: SubmitExecution,
    ) -> Result<Execution, EngineError> {
        let parent = self.get(parent_id).await?;
        if parent.is_terminal() {
            return Err(EngineError::Conflict("parent is terminal".into()));
        }
        if self.children(parent_id).await?.len() >= MAX_CHILDREN {
            return Err(EngineError::Conflict(format!(
                "maximum children per execution ({MAX_CHILDREN}) exceeded"
            )));
        }
        let now = self.clock.now();
        let mut execution = Execution::accept(command, now)?;
        execution.attach_parent(&parent, MAX_EXECUTION_DEPTH, now)?;
        let ready_event = execution.mark_ready(now)?;
        let events = vec![
            ExecutionEvent::Accepted {
                execution_id: execution.id.clone(),
                at: now,
            },
            ready_event,
        ];
        self.store.insert(execution.clone(), events.clone()).await?;
        self.push_events(events);
        Ok(execution)
    }

    /// Submit a child with an atomic reservation against the parent budget.
    pub async fn submit_child_with_budget(
        &self,
        parent_id: &ExecutionId,
        command: SubmitExecution,
        budget: Budget,
    ) -> Result<Execution, EngineError> {
        let parent = self.get(parent_id).await?;
        if parent.is_terminal() {
            return Err(EngineError::Conflict("parent is terminal".into()));
        }
        if self.children(parent_id).await?.len() >= MAX_CHILDREN {
            return Err(EngineError::Conflict(format!(
                "maximum children per execution ({MAX_CHILDREN}) exceeded"
            )));
        }
        let now = self.clock.now();
        self.store
            .update(parent_id, |parent| {
                parent.reserve_budget(&budget)?;
                parent.updated_at = now;
                Ok(((), Vec::new()))
            })
            .await?;

        let mut execution = Execution::accept(command, now)?;
        execution.attach_parent(&parent, MAX_EXECUTION_DEPTH, now)?;
        execution.budget = budget.clone();
        let ready_event = execution.mark_ready(now)?;
        let events = vec![
            ExecutionEvent::Accepted {
                execution_id: execution.id.clone(),
                at: now,
            },
            ready_event,
        ];
        if let Err(error) = self.store.insert(execution.clone(), events.clone()).await {
            let _ = self
                .store
                .update(parent_id, |parent| {
                    parent.release_budget(&budget, &Usage::default());
                    Ok(((), Vec::new()))
                })
                .await;
            return Err(error);
        }
        self.push_events(events);
        Ok(execution)
    }

    /// Direct children of an execution.
    pub async fn children(&self, parent_id: &ExecutionId) -> Result<Vec<Execution>, EngineError> {
        self.store.list_by_parent(parent_id).await
    }

    /// Set the execution budget.
    pub async fn set_budget(
        &self,
        id: &ExecutionId,
        budget: Budget,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        self.store
            .update(id, |execution| {
                execution.set_budget(budget.clone(), now)?;
                Ok(((), Vec::new()))
            })
            .await?;
        self.get(id).await
    }

    /// Add token/cost usage and emit a budget event when the cap is crossed.
    pub async fn charge(
        &self,
        lease: &Lease,
        tokens: u64,
        cost_micros: u64,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let (_, events) = self
            .store
            .update(&lease.execution_id, |execution| {
                let exceeded = execution.charge(lease, tokens, cost_micros, now)?;
                let events = if exceeded {
                    vec![ExecutionEvent::BudgetExceeded {
                        execution_id: lease.execution_id.clone(),
                        tokens: execution.usage.tokens,
                        cost_micros: execution.usage.cost_micros,
                        at: now,
                    }]
                } else {
                    Vec::new()
                };
                Ok(((), events))
            })
            .await?;
        self.push_events(events);
        self.get(&lease.execution_id).await
    }

    /// Set one keyed state value under the worker lease.
    pub async fn set_state(
        &self,
        lease: &Lease,
        key: impl Into<String>,
        value: JsonValue,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let key = key.into();
        let (event, _) = self
            .store
            .update(&lease.execution_id, |execution| {
                let event = execution.set_state(lease, key.clone(), value.clone(), now)?;
                Ok((event.clone(), vec![event]))
            })
            .await?;
        self.push_event(event);
        self.get(&lease.execution_id).await
    }

    /// Delete one keyed state value under the worker lease.
    pub async fn delete_state(&self, lease: &Lease, key: &str) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let (event, _) = self
            .store
            .update(&lease.execution_id, |execution| {
                let event = execution.delete_state(lease, key, now)?;
                Ok((event.clone(), vec![event]))
            })
            .await?;
        self.push_event(event);
        self.get(&lease.execution_id).await
    }

    /// Read all keyed state for an execution.
    pub async fn state(
        &self,
        id: &ExecutionId,
    ) -> Result<BTreeMap<String, JsonValue>, EngineError> {
        Ok(self.get(id).await?.state)
    }

    /// Re-pin a paused execution to a new workload version before resuming it.
    pub async fn reassign_version(
        &self,
        id: &ExecutionId,
        version: impl Into<String>,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let version = version.into();
        let (_, events) = self
            .store
            .update(id, |execution| {
                if !execution.paused {
                    return Err(EngineError::Conflict(
                        "pause the execution before reassigning its version".into(),
                    ));
                }
                let from_version = execution.workload.version.clone();
                if from_version == version {
                    return Ok(((), Vec::new()));
                }
                execution.workload.version = version.clone();
                execution.updated_at = now;
                Ok((
                    (),
                    vec![ExecutionEvent::VersionReassigned {
                        execution_id: execution.id.clone(),
                        from_version,
                        to_version: version.clone(),
                        at: now,
                    }],
                ))
            })
            .await?;
        self.push_events(events);
        self.get(id).await
    }

    /// Structural shadow replay: which live runs would break on a target version.
    pub async fn deploy_impact(
        &self,
        workload: &str,
        from_version: &str,
        to_version: &str,
    ) -> Result<DeployImpact, EngineError> {
        let target = self.store.get_contract(workload, to_version).await?;
        let executions = self
            .store
            .list_active_by_workload(workload, from_version)
            .await?;
        let mut breaking = Vec::new();
        let mut safe = Vec::new();
        for execution in executions {
            let mut missing_steps = Vec::new();
            let mut changed_steps = Vec::new();
            for step in execution.steps.values() {
                if target
                    .as_ref()
                    .is_some_and(|contract| contract.dynamic_keys)
                {
                    let allowed = target
                        .as_ref()
                        .is_some_and(|contract| contract.allowed_kinds.contains(&step.kind));
                    if !allowed {
                        changed_steps.push(step.key.clone());
                    }
                    continue;
                }
                match target
                    .as_ref()
                    .and_then(|contract| contract.steps.iter().find(|item| item.key == step.key))
                {
                    None => missing_steps.push(step.key.clone()),
                    Some(contract) if contract.kind != step.kind => {
                        changed_steps.push(step.key.clone());
                    }
                    Some(_) => {}
                }
            }
            let impact = ImpactExecution {
                execution_id: execution.id,
                status: execution.status,
                committed_steps: execution.steps.len(),
                missing_steps,
                changed_steps,
            };
            if impact.is_breaking() {
                breaking.push(impact);
            } else {
                safe.push(impact);
            }
        }
        Ok(DeployImpact {
            workload: workload.to_owned(),
            from_version: from_version.to_owned(),
            to_version: to_version.to_owned(),
            target_contract_found: target.is_some(),
            breaking,
            safe,
        })
    }

    /// Advance due executions: timers, retries, and expired leases.
    pub async fn tick(&self) -> Result<Vec<ExecutionEvent>, EngineError> {
        const BATCH_SIZE: usize = 256;
        let now = self.clock.now();
        let mut emitted = Vec::new();
        let mut processed = HashSet::new();
        loop {
            let due_ids = self.store.list_due_ids(now, BATCH_SIZE).await?;
            if due_ids.is_empty() {
                break;
            }
            let batch_len = due_ids.len();
            let mut progressed = false;
            for id in due_ids {
                if !processed.insert(id.clone()) {
                    continue;
                }
                progressed = true;
                match self
                    .store
                    .update(&id, |current| {
                        let events = current.tick(now)?;
                        Ok((events.clone(), events))
                    })
                    .await
                {
                    Ok((events, _)) => emitted.extend(events),
                    Err(EngineError::NotFound(_)) => continue,
                    Err(error) => return Err(error),
                }
            }
            if !progressed || batch_len < BATCH_SIZE {
                break;
            }
        }
        self.push_events(emitted.clone());
        Ok(emitted)
    }
}
