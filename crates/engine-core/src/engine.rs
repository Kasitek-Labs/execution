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
    pub fn submit(&mut self, command: SubmitExecution) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        if let Some(key) = command.idempotency_key.as_deref() {
            if let Some(existing_id) = self.store.find_by_idempotency(key)? {
                let existing = self
                    .store
                    .get(&existing_id)?
                    .ok_or_else(|| EngineError::NotFound(existing_id.to_string()))?;
                if existing.workload == command.workload && existing.input == command.input {
                    return Ok(existing);
                }
                return Err(EngineError::IdempotencyConflict);
            }
        }

        let mut execution = Execution::accept(command, now)?;
        let ready_event = execution.mark_ready(now)?;
        self.store.insert(execution.clone())?;
        self.events.push(ExecutionEvent::Accepted {
            execution_id: execution.id.clone(),
            at: now,
        });
        self.events.push(ready_event);
        Ok(execution)
    }

    /// Lease the next ready execution, if any.
    pub fn lease(&mut self, worker: WorkerId, lease_ms: u64) -> Result<Option<Lease>, EngineError> {
        let now = self.clock.now();
        let lease = self.store.claim_next(&worker, now, lease_ms)?;
        if let Some(lease) = &lease {
            self.events.push(ExecutionEvent::Leased {
                execution_id: lease.execution_id.clone(),
                attempt_id: lease.attempt_id.clone(),
                worker_id: lease.worker_id.clone(),
                fencing_token: lease.fencing_token,
                expires_at: lease.expires_at,
                at: now,
            });
        }
        Ok(lease)
    }

    /// Extend a lease.
    pub fn heartbeat(&mut self, lease: &Lease, lease_ms: u64) -> Result<Lease, EngineError> {
        let now = self.clock.now();
        let expires_at = self.store.update(&lease.execution_id, |execution| {
            execution.heartbeat(lease, now, lease_ms)
        })?;
        let updated = Lease {
            expires_at,
            ..lease.clone()
        };
        self.events.push(ExecutionEvent::Heartbeat {
            execution_id: updated.execution_id.clone(),
            attempt_id: updated.attempt_id.clone(),
            expires_at: updated.expires_at,
            at: now,
        });
        Ok(updated)
    }

    pub fn get(&self, id: &ExecutionId) -> Result<Execution, EngineError> {
        self.store
            .get(id)?
            .ok_or_else(|| EngineError::NotFound(id.to_string()))
    }

    pub fn list(&self) -> Result<Vec<Execution>, EngineError> {
        self.store.list()
    }

    pub fn get_step(
        &self,
        id: &ExecutionId,
        key: &StepKey,
    ) -> Result<Option<StepRecord>, EngineError> {
        Ok(self.get(id)?.steps.get(key).cloned())
    }

    /// Commit a durable step. Re-committing the same key returns the original.
    pub fn commit_step(
        &mut self,
        lease: &Lease,
        key: StepKey,
        kind: StepKind,
        input: JsonValue,
        output: JsonValue,
    ) -> Result<StepRecord, EngineError> {
        let now = self.clock.now();
        let key_for_event = key.clone();
        let outcome = self.store.update(&lease.execution_id, |execution| {
            execution.commit_step(lease, key, kind, input, output, now)
        })?;
        match outcome {
            StepCommitOutcome::Committed(record) => {
                self.events.push(ExecutionEvent::StepCommitted {
                    execution_id: lease.execution_id.clone(),
                    step_key: key_for_event,
                    attempt_id: lease.attempt_id.clone(),
                    at: now,
                });
                Ok(record)
            }
            StepCommitOutcome::AlreadyCommitted(record) => Ok(record),
        }
    }

    pub fn complete(&mut self, lease: &Lease, output: JsonValue) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        self.store.update(&lease.execution_id, |execution| {
            execution.complete(lease, output, now)
        })?;
        self.events.push(ExecutionEvent::Completed {
            execution_id: lease.execution_id.clone(),
            at: now,
        });
        self.get(&lease.execution_id)
    }

    pub fn fail(&mut self, lease: &Lease, error: ExecutionError) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let error_for_event = error.clone();
        let outcome = self.store.update(&lease.execution_id, |execution| {
            execution.fail(lease, error.clone(), now)
        })?;
        match outcome {
            FailureOutcome::RetryScheduled {
                next_attempt_at,
                attempt_number,
            } => {
                self.events.push(ExecutionEvent::RetryScheduled {
                    execution_id: lease.execution_id.clone(),
                    attempt_number,
                    next_attempt_at,
                    error: error_for_event,
                    at: now,
                });
            }
            FailureOutcome::Failed => {
                self.events.push(ExecutionEvent::Failed {
                    execution_id: lease.execution_id.clone(),
                    error: error_for_event,
                    at: now,
                });
            }
        }
        self.get(&lease.execution_id)
    }

    pub fn suspend(
        &mut self,
        lease: &Lease,
        op_id: StepKey,
        kind: WaitKind,
    ) -> Result<SuspendOutcome, EngineError> {
        let now = self.clock.now();
        let op_id_for_event = op_id.clone();
        let outcome = self.store.update(&lease.execution_id, |execution| {
            execution.suspend(lease, op_id, kind, now)
        })?;
        match &outcome {
            SuspendOutcome::Waiting(wait) => {
                self.events.push(ExecutionEvent::WaitSuspended {
                    execution_id: lease.execution_id.clone(),
                    wait_id: wait.id.clone(),
                    op_id: op_id_for_event,
                    at: now,
                });
            }
            SuspendOutcome::Resolved { wait, step } => {
                self.events.push(ExecutionEvent::WaitSuspended {
                    execution_id: lease.execution_id.clone(),
                    wait_id: wait.id.clone(),
                    op_id: op_id_for_event.clone(),
                    at: now,
                });
                self.events.push(ExecutionEvent::WaitResolved {
                    execution_id: lease.execution_id.clone(),
                    wait_id: wait.id.clone(),
                    op_id: step.key.clone(),
                    at: now,
                });
            }
        }
        Ok(outcome)
    }

    pub fn resolve_wait(
        &mut self,
        id: &ExecutionId,
        wait_id: &WaitId,
        resolution: WaitResolution,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let step = self.store.update(id, |execution| {
            execution.resolve_wait(wait_id, resolution.clone(), now)
        })?;
        self.events.push(ExecutionEvent::WaitResolved {
            execution_id: id.clone(),
            wait_id: wait_id.clone(),
            op_id: step.key,
            at: now,
        });
        self.get(id)
    }

    pub fn signal(
        &mut self,
        id: &ExecutionId,
        name: impl Into<String>,
        payload: JsonValue,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let name = name.into();
        let name_for_event = name.clone();
        let outcome = self.store.update(id, |execution| {
            execution.signal(name.clone(), payload.clone(), now)
        })?;
        match outcome {
            SignalOutcome::Resolved(step) => {
                self.events.push(ExecutionEvent::SignalDelivered {
                    execution_id: id.clone(),
                    name: name_for_event,
                    op_id: step.key,
                    at: now,
                });
            }
            SignalOutcome::Queued => {
                self.events.push(ExecutionEvent::SignalQueued {
                    execution_id: id.clone(),
                    name: name_for_event,
                    at: now,
                });
            }
        }
        self.get(id)
    }

    pub fn cancel(
        &mut self,
        id: &ExecutionId,
        reason: impl Into<String>,
    ) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        let reason = reason.into();
        self.store
            .update(id, |execution| execution.cancel(reason.clone(), now))?;
        self.events.push(ExecutionEvent::Cancelled {
            execution_id: id.clone(),
            reason,
            at: now,
        });
        self.get(id)
    }

    pub fn pause(&mut self, id: &ExecutionId) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        self.store.update(id, |execution| execution.pause(now))?;
        self.events.push(ExecutionEvent::Paused {
            execution_id: id.clone(),
            at: now,
        });
        self.get(id)
    }

    pub fn resume(&mut self, id: &ExecutionId) -> Result<Execution, EngineError> {
        let now = self.clock.now();
        self.store.update(id, |execution| execution.resume(now))?;
        self.events.push(ExecutionEvent::Resumed {
            execution_id: id.clone(),
            at: now,
        });
        self.get(id)
    }

    /// Advance every execution: timers, retries, and expired leases.
    pub fn tick(&mut self) -> Result<Vec<ExecutionEvent>, EngineError> {
        let now = self.clock.now();
        let executions = self.store.list()?;
        let mut emitted = Vec::new();
        for execution in executions {
            if execution.is_terminal() {
                continue;
            }
            let events = self
                .store
                .update(&execution.id, |current| current.tick(now))?;
            emitted.extend(events);
        }
        self.events.extend(emitted.iter().cloned());
        Ok(emitted)
    }
}
