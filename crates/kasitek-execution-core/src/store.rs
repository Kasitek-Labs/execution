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
        &mut self,
        execution: Execution,
        events: Vec<ExecutionEvent>,
    ) -> Result<(), EngineError>;
    async fn get(&self, id: &ExecutionId) -> Result<Option<Execution>, EngineError>;
    async fn update<F, T>(
        &mut self,
        id: &ExecutionId,
        update: F,
    ) -> Result<(T, Vec<ExecutionEvent>), EngineError>
    where
        F: FnOnce(&mut Execution) -> Result<(T, Vec<ExecutionEvent>), EngineError> + Send,
        T: Send;
    async fn find_by_idempotency(&self, key: &str) -> Result<Option<ExecutionId>, EngineError>;
    async fn list(&self) -> Result<Vec<Execution>, EngineError>;
    async fn claim_next(
        &mut self,
        worker: &WorkerId,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Option<(Lease, Vec<ExecutionEvent>)>, EngineError>;
    async fn put_contract(&mut self, contract: WorkloadContract) -> Result<(), EngineError>;
    async fn get_contract(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, EngineError>;
}

/// In-memory store used by unit tests, simulation, and the CLI's ephemeral mode.
#[derive(Debug, Default)]
pub struct InMemoryStore {
    executions: BTreeMap<ExecutionId, Execution>,
    idempotency: BTreeMap<String, ExecutionId>,
    contracts: BTreeMap<(String, String), WorkloadContract>,
}

impl InMemoryStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.executions.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.executions.is_empty()
    }
}

#[async_trait]
impl Store for InMemoryStore {
    async fn insert(
        &mut self,
        execution: Execution,
        _events: Vec<ExecutionEvent>,
    ) -> Result<(), EngineError> {
        if self.executions.contains_key(&execution.id) {
            return Err(EngineError::Conflict(format!(
                "execution {} already exists",
                execution.id
            )));
        }
        if let Some(key) = execution.idempotency_key.as_deref() {
            if self.idempotency.contains_key(key) {
                return Err(EngineError::IdempotencyConflict);
            }
            self.idempotency
                .insert(key.to_owned(), execution.id.clone());
        }
        self.executions.insert(execution.id.clone(), execution);
        Ok(())
    }

    async fn get(&self, id: &ExecutionId) -> Result<Option<Execution>, EngineError> {
        Ok(self.executions.get(id).cloned())
    }

    async fn update<F, T>(
        &mut self,
        id: &ExecutionId,
        update: F,
    ) -> Result<(T, Vec<ExecutionEvent>), EngineError>
    where
        F: FnOnce(&mut Execution) -> Result<(T, Vec<ExecutionEvent>), EngineError> + Send,
        T: Send,
    {
        let execution = self
            .executions
            .get_mut(id)
            .ok_or_else(|| EngineError::NotFound(id.to_string()))?;
        update(execution)
    }

    async fn find_by_idempotency(&self, key: &str) -> Result<Option<ExecutionId>, EngineError> {
        Ok(self.idempotency.get(key).cloned())
    }

    async fn list(&self) -> Result<Vec<Execution>, EngineError> {
        Ok(self.executions.values().cloned().collect())
    }

    async fn claim_next(
        &mut self,
        worker: &WorkerId,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Option<(Lease, Vec<ExecutionEvent>)>, EngineError> {
        let mut candidates: Vec<ExecutionId> = self
            .executions
            .values()
            .filter(|execution| execution.status == ExecutionStatus::Ready && !execution.paused)
            .map(|execution| execution.id.clone())
            .collect();
        candidates.sort_by(|left, right| {
            self.executions
                .get(left)
                .map(|execution| (execution.created_at, execution.id.clone()))
                .cmp(
                    &self
                        .executions
                        .get(right)
                        .map(|execution| (execution.created_at, execution.id.clone())),
                )
        });

        for id in candidates {
            let Some(execution) = self.executions.get_mut(&id) else {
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

    async fn put_contract(&mut self, contract: WorkloadContract) -> Result<(), EngineError> {
        self.contracts.insert(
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
            .contracts
            .get(&(workload.to_owned(), version.to_owned()))
            .cloned())
    }
}
