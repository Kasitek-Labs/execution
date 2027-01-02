//! Persistence port and an in-memory implementation for tests and embedded use.

use async_trait::async_trait;
use kasitek_execution_contracts::{
    EngineError, Execution, ExecutionEvent, ExecutionId, ExecutionStatus, Lease, Timestamp,
    WorkerId, WorkloadContract,
};
use std::collections::BTreeMap;

/// Atomic persistence port used by the engine.
///
/// Implementations must make `insert`, `update`, and `claim_next` atomic,
/// including the events returned for persistence. The PostgreSQL implementation
/// uses row locks and `SKIP LOCKED`; the SQLite implementation uses a single
/// writer transaction.
#[async_trait]
pub trait Store: Send {
    async fn insert(
        &self,
        execution: Execution,
        events: Vec<ExecutionEvent>,
    ) -> Result<(), EngineError>;
    async fn get(&self, id: &ExecutionId) -> Result<Option<Execution>, EngineError>;
    async fn update<F, T>(
        &self,
        id: &ExecutionId,
        update: F,
    ) -> Result<(T, Vec<ExecutionEvent>), EngineError>
    where
        F: FnOnce(&mut Execution) -> Result<(T, Vec<ExecutionEvent>), EngineError> + Send,
        T: Send;
    async fn find_by_idempotency(&self, key: &str) -> Result<Option<ExecutionId>, EngineError>;
    async fn ping(&self) -> Result<(), EngineError>;
    async fn list(&self) -> Result<Vec<Execution>, EngineError>;
    async fn list_due_ids(
        &self,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<ExecutionId>, EngineError>;
    async fn list_by_parent(&self, parent_id: &ExecutionId) -> Result<Vec<Execution>, EngineError>;
    async fn list_active_by_workload(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Vec<Execution>, EngineError>;
    async fn claim_next(
        &self,
        worker: &WorkerId,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Option<(Lease, Vec<ExecutionEvent>)>, EngineError>;
    async fn put_contract(&self, contract: WorkloadContract) -> Result<(), EngineError>;
    /// Remove an execution and all of its dependent rows/records.
    async fn delete(&self, id: &ExecutionId) -> Result<(), EngineError>;
    async fn get_contract(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, EngineError>;
}

/// In-memory store used by unit tests, simulation, and the CLI's ephemeral mode.
#[derive(Debug, Default)]
struct InMemoryInner {
    executions: BTreeMap<ExecutionId, Execution>,
    idempotency: BTreeMap<String, ExecutionId>,
    contracts: BTreeMap<(String, String), WorkloadContract>,
}

/// In-memory store used by unit tests, simulation, and the CLI's ephemeral mode.
/// Interior mutability lets one store be shared across engine replicas/tasks.
#[derive(Debug, Default)]
pub struct InMemoryStore {
    inner: std::sync::Mutex<InMemoryInner>,
}

impl InMemoryStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, InMemoryInner> {
        self.inner.lock().expect("in-memory store lock poisoned")
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().executions.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock().executions.is_empty()
    }
}

#[async_trait]
impl Store for InMemoryStore {
    async fn insert(
        &self,
        execution: Execution,
        _events: Vec<ExecutionEvent>,
    ) -> Result<(), EngineError> {
        let mut inner = self.lock();
        if inner.executions.contains_key(&execution.id) {
            return Err(EngineError::Conflict(format!(
                "execution {} already exists",
                execution.id
            )));
        }
        if let Some(key) = execution.idempotency_key.as_deref() {
            if inner.idempotency.contains_key(key) {
                return Err(EngineError::IdempotencyConflict);
            }
            inner
                .idempotency
                .insert(key.to_owned(), execution.id.clone());
        }
        inner.executions.insert(execution.id.clone(), execution);
        Ok(())
    }

    async fn get(&self, id: &ExecutionId) -> Result<Option<Execution>, EngineError> {
        Ok(self.lock().executions.get(id).cloned())
    }

    async fn update<F, T>(
        &self,
        id: &ExecutionId,
        update: F,
    ) -> Result<(T, Vec<ExecutionEvent>), EngineError>
    where
        F: FnOnce(&mut Execution) -> Result<(T, Vec<ExecutionEvent>), EngineError> + Send,
        T: Send,
    {
        let mut inner = self.lock();
        let execution = inner
            .executions
            .get_mut(id)
            .ok_or_else(|| EngineError::NotFound(id.to_string()))?;
        update(execution)
    }

    async fn find_by_idempotency(&self, key: &str) -> Result<Option<ExecutionId>, EngineError> {
        Ok(self.lock().idempotency.get(key).cloned())
    }

    async fn ping(&self) -> Result<(), EngineError> {
        Ok(())
    }

    async fn list(&self) -> Result<Vec<Execution>, EngineError> {
        Ok(self.lock().executions.values().cloned().collect())
    }

    async fn list_due_ids(
        &self,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<ExecutionId>, EngineError> {
        let mut due: Vec<(Timestamp, ExecutionId)> = self
            .lock()
            .executions
            .values()
            .filter_map(|execution| {
                let wake_at = execution.next_wake_at()?;
                (wake_at <= now).then(|| (wake_at, execution.id.clone()))
            })
            .collect();
        due.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        due.truncate(limit);
        Ok(due.into_iter().map(|(_, id)| id).collect())
    }

    async fn list_by_parent(&self, parent_id: &ExecutionId) -> Result<Vec<Execution>, EngineError> {
        let mut children: Vec<Execution> = self
            .lock()
            .executions
            .values()
            .filter(|execution| execution.parent_id.as_ref() == Some(parent_id))
            .cloned()
            .collect();
        children.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(children)
    }

    async fn list_active_by_workload(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Vec<Execution>, EngineError> {
        let mut matches: Vec<Execution> = self
            .lock()
            .executions
            .values()
            .filter(|execution| {
                !execution.is_terminal()
                    && execution.workload.name == workload
                    && execution.workload.version == version
            })
            .cloned()
            .collect();
        matches.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(matches)
    }

    async fn claim_next(
        &self,
        worker: &WorkerId,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Option<(Lease, Vec<ExecutionEvent>)>, EngineError> {
        let mut inner = self.lock();
        let mut candidates: Vec<ExecutionId> = inner
            .executions
            .values()
            .filter(|execution| execution.status == ExecutionStatus::Ready && !execution.paused)
            .map(|execution| execution.id.clone())
            .collect();
        candidates.sort_by(|left, right| {
            inner
                .executions
                .get(left)
                .map(|execution| (execution.created_at, execution.id.clone()))
                .cmp(
                    &inner
                        .executions
                        .get(right)
                        .map(|execution| (execution.created_at, execution.id.clone())),
                )
        });

        for id in candidates {
            let Some(execution) = inner.executions.get_mut(&id) else {
                continue;
            };
            match execution.lease(worker.clone(), now, lease_ms) {
                Ok(lease) => {
                    let event = ExecutionEvent::Leased {
                        execution_id: lease.execution_id.clone(),
                        attempt_id: lease.attempt_id.clone(),
                        worker_id: lease.worker_id.clone(),
                        fencing_token: lease.fencing_token,
                        expires_at: lease.expires_at,
                        at: now,
                    };
                    return Ok(Some((lease, vec![event])));
                }
                Err(EngineError::InvalidTransition(_) | EngineError::Conflict(_)) => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    async fn delete(&self, id: &ExecutionId) -> Result<(), EngineError> {
        let mut inner = self.lock();
        inner.executions.remove(id);
        inner.idempotency.retain(|_, v| v != id);
        Ok(())
    }

    async fn put_contract(&self, contract: WorkloadContract) -> Result<(), EngineError> {
        self.lock().contracts.insert(
            (contract.workload.clone(), contract.version.clone()),
            contract,
        );
        Ok(())
    }

    async fn get_contract(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, EngineError> {
        Ok(self
            .lock()
            .contracts
            .get(&(workload.to_owned(), version.to_owned()))
            .cloned())
    }
}
