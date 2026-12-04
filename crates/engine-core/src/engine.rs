//! Engine facade over a [`Store`] and a [`Clock`].

use crate::clock::Clock;
use crate::store::Store;
use engine_contracts::{
    EngineError, Execution, ExecutionError, ExecutionEvent, ExecutionId, FailureOutcome, JsonValue,
    Lease, SignalOutcome, StepCommitOutcome, StepKey, StepKind, StepRecord, SubmitExecution,
    SuspendOutcome, WaitId, WaitKind, WaitResolution, WorkerId,
};

/// Command and query facade used by the CLI, server, and embedded hosts.
pub struct Engine<S: Store> {
    store: S,
    clock: Box<dyn Clock>,
    events: Vec<ExecutionEvent>,
}

impl<S: Store> Engine<S> {
    #[must_use]
    pub fn new(store: S, clock: Box<dyn Clock>) -> Self {
        Self {
            store,
            clock,
            events: Vec::new(),
        }
    }

    #[must_use]
    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    #[must_use]
    pub fn now(&self) -> engine_contracts::Timestamp {
        self.clock.now()
    }

    /// Drain events emitted since the last call.
    pub fn take_events(&mut self) -> Vec<ExecutionEvent> {
        std::mem::take(&mut self.events)
    }

    /// Accept an execution. Idempotency keys return the original execution.
    pub async fn submit(&mut self, command: SubmitExecution) -> Result<Execution, EngineError> {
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
        self.events.extend(events);
        Ok(execution)
    }

    /// Lease the next ready execution, if any.
    pub async fn lease(
        &mut self,
        worker: WorkerId,
        lease_ms: u64,
    ) -> Result<Option<Lease>, EngineError> {
        let now = self.clock.now();
        let Some((lease, events)) = self.store.claim_next(&worker, now, lease_ms).await? else {
            return Ok(None);
        };
        self.events.extend(events);
        Ok(Some(lease))
    }

    /// Extend a lease.
    pub async fn heartbeat(&mut self, lease: &Lease, lease_ms: u64) -> Result<Lease, EngineError> {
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
        self.events.extend(events);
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
        &mut self,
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
        self.events.extend(events);
        match outcome {
            StepCommitOutcome::Committed(record) | StepCommitOutcome::AlreadyCommitted(record) => {
                Ok(record)
            }
        }
    }

    pub async fn complete(
        &mut self,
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
        self.events.extend(events);
        self.get(&lease.execution_id).await
    }

    pub async fn fail(
        &mut self,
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
        self.events.extend(events);
        match outcome {
            FailureOutcome::RetryScheduled { .. } | FailureOutcome::Failed => {
                self.get(&lease.execution_id).await
            }
        }
    }

    pub async fn suspend(
        &mut self,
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
        self.events.extend(events);
        Ok(outcome)
    }

    pub async fn resolve_wait(
        &mut self,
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
        self.events.extend(events);
        self.get(id).await
    }

    pub async fn signal(
        &mut self,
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
        self.events.extend(events);
        match outcome {
            SignalOutcome::Resolved(_) | SignalOutcome::Queued => self.get(id).await,
        }
    }

    pub async fn cancel(
        &mut self,
        id: &ExecutionId,
        reason: impl Into<String>,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let reason = reason.into();
        let reason_for_event = reason.clone();
        let (_, events) = self
            .store
            .update(id, |execution| {
                execution.cancel(reason.clone(), now)?;
                Ok((
                    (),
                    vec![ExecutionEvent::Cancelled {
                        execution_id: id.clone(),
                        reason: reason_for_event.clone(),
                        at: now,
                    }],
                ))
            })
            .await?;
        self.events.extend(events);
        self.get(id).await
    }

    pub async fn pause(&mut self, id: &ExecutionId) -> Result<Execution, EngineError> {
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
        self.events.extend(events);
        self.get(id).await
    }

    pub async fn resume(&mut self, id: &ExecutionId) -> Result<Execution, EngineError> {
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
        self.events.extend(events);
        self.get(id).await
    }

    /// Advance every execution: timers, retries, and expired leases.
    pub async fn tick(&mut self) -> Result<Vec<ExecutionEvent>, EngineError> {
        let now = self.clock.now();
        let executions = self.store.list().await?;
        let mut emitted = Vec::new();
        for execution in executions {
            if execution.is_terminal() {
                continue;
            }
            let (events, _) = self
                .store
                .update(&execution.id, |current| {
                    let events = current.tick(now)?;
                    Ok((events.clone(), events))
                })
                .await?;
            emitted.extend(events);
        }
        self.events.extend(emitted.iter().cloned());
        Ok(emitted)
    }
}
