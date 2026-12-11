//! PostgreSQL store for KasiTek Execution.
//!
//! Uses one row per execution for the aggregate and normalized derived tables
//! for steps, attempts, waits, signals, events, and idempotency keys. Every
//! operation runs in a transaction; `claim_next` uses `FOR UPDATE SKIP LOCKED`.

use async_trait::async_trait;
use kasitek_execution_contracts::{
    EngineError, Execution, ExecutionEvent, ExecutionId, Lease, Timestamp, WorkerId,
    WorkloadContract,
};
use kasitek_execution_core::Store;
use sqlx::postgres::{PgPool, PgPoolOptions, Postgres};
use sqlx::Transaction;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS executions (
    id TEXT PRIMARY KEY,
    status TEXT NOT NULL,
    workload_name TEXT NOT NULL,
    workload_version TEXT NOT NULL,
    idempotency_key TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    paused BOOLEAN NOT NULL,
    state_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_executions_ready
    ON executions(status, paused, created_at);
CREATE TABLE IF NOT EXISTS steps (
    execution_id TEXT NOT NULL,
    step_key TEXT NOT NULL,
    kind TEXT NOT NULL,
    committed_at BIGINT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (execution_id, step_key)
);
CREATE TABLE IF NOT EXISTS attempts (
    execution_id TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    started_at BIGINT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (execution_id, attempt_id)
);
CREATE TABLE IF NOT EXISTS waits (
    execution_id TEXT PRIMARY KEY,
    wait_id TEXT NOT NULL,
    wait_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS signals (
    execution_id TEXT NOT NULL,
    sequence BIGINT NOT NULL,
    name TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    PRIMARY KEY (execution_id, sequence)
);
CREATE TABLE IF NOT EXISTS events (
    id BIGSERIAL PRIMARY KEY,
    execution_id TEXT NOT NULL,
    sequence BIGINT NOT NULL,
    at BIGINT NOT NULL,
    event_json TEXT NOT NULL,
    UNIQUE (execution_id, sequence)
);
CREATE INDEX IF NOT EXISTS idx_events_execution
    ON events(execution_id, sequence);
CREATE TABLE IF NOT EXISTS idempotency_keys (
    key TEXT PRIMARY KEY,
    execution_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workload_contracts (
    workload TEXT NOT NULL,
    version TEXT NOT NULL,
    contract_json TEXT NOT NULL,
    PRIMARY KEY (workload, version)
);
"#;

/// A PostgreSQL-backed store.
#[derive(Clone)]
pub struct PgStore {
    pool: PgPool,
}

impl PgStore {
    /// Connect and create the schema if needed.
    pub async fn connect(database_url: &str) -> Result<Self, EngineError> {
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect(database_url)
            .await
            .map_err(sql_error)?;
        let store = Self { pool };
        store.migrate().await?;
        Ok(store)
    }

    #[must_use]
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    #[must_use]
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    async fn migrate(&self) -> Result<(), EngineError> {
        let mut connection = self.pool.acquire().await.map_err(sql_error)?;
        sqlx::query("SELECT pg_advisory_lock(4815162342)")
            .execute(&mut *connection)
            .await
            .map_err(sql_error)?;
        let result = sqlx::raw_sql(SCHEMA).execute(&mut *connection).await;
        let unlock = sqlx::query("SELECT pg_advisory_unlock(4815162342)")
            .execute(&mut *connection)
            .await;
        result.map_err(sql_error)?;
        unlock.map_err(sql_error)?;
        Ok(())
    }

    /// Clear all engine tables. Test and local-development only.
    pub async fn reset(&self) -> Result<(), EngineError> {
        sqlx::raw_sql(
            "TRUNCATE TABLE executions, steps, attempts, waits, signals, events, idempotency_keys,
             workload_contracts RESTART IDENTITY",
        )
        .execute(&self.pool)
        .await
        .map_err(sql_error)?;
        Ok(())
    }

    /// Read persisted events for one execution.
    pub async fn events(&self, id: &ExecutionId) -> Result<Vec<ExecutionEvent>, EngineError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT event_json FROM events WHERE execution_id = $1 ORDER BY sequence ASC",
        )
        .bind(id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(sql_error)?;
        rows.into_iter()
            .map(|json| serde_json::from_str(&json).map_err(json_error))
            .collect()
    }

    /// Purge terminal executions updated before `before`. Returns the row count.
    pub async fn purge_terminal_before(&self, before: Timestamp) -> Result<u64, EngineError> {
        let mut tx = self.pool.begin().await.map_err(sql_error)?;
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM executions
             WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < $1",
        )
        .bind(timestamp_i64(before))
        .fetch_one(&mut *tx)
        .await
        .map_err(sql_error)?;
        for table in ["steps", "attempts", "waits", "signals", "events"] {
            let sql = format!(
                "DELETE FROM {table} WHERE execution_id IN
                 (SELECT id FROM executions
                  WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < $1)"
            );
            sqlx::query(&sql)
                .bind(timestamp_i64(before))
                .execute(&mut *tx)
                .await
                .map_err(sql_error)?;
        }
        sqlx::query(
            "DELETE FROM idempotency_keys WHERE execution_id IN
             (SELECT id FROM executions
              WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < $1)",
        )
        .bind(timestamp_i64(before))
        .execute(&mut *tx)
        .await
        .map_err(sql_error)?;
        sqlx::query(
            "DELETE FROM executions
             WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < $1",
        )
        .bind(timestamp_i64(before))
        .execute(&mut *tx)
        .await
        .map_err(sql_error)?;
        tx.commit().await.map_err(sql_error)?;
        Ok(u64::try_from(count).unwrap_or(u64::MAX))
    }
}

#[async_trait]
impl Store for PgStore {
    async fn insert(
        &self,
        execution: Execution,
        events: Vec<ExecutionEvent>,
    ) -> Result<(), EngineError> {
        let mut tx = self.pool.begin().await.map_err(sql_error)?;
        let exists: Option<String> = sqlx::query_scalar("SELECT id FROM executions WHERE id = $1")
            .bind(execution.id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .map_err(sql_error)?;
        if exists.is_some() {
            return Err(EngineError::Conflict(format!(
                "execution {} already exists",
                execution.id
            )));
        }
        save_execution(&mut tx, &execution, &events).await?;
        tx.commit().await.map_err(sql_error)?;
        Ok(())
    }

    async fn get(&self, id: &ExecutionId) -> Result<Option<Execution>, EngineError> {
        load_execution(&self.pool, id).await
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
        let mut tx = self.pool.begin().await.map_err(sql_error)?;
        let state_json: Option<String> =
            sqlx::query_scalar("SELECT state_json FROM executions WHERE id = $1 FOR UPDATE")
                .bind(id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .map_err(sql_error)?;
        let mut execution = state_json
            .map(|json| parse_execution(&json))
            .transpose()?
            .ok_or_else(|| EngineError::NotFound(id.to_string()))?;
        let (result, events) = update(&mut execution)?;
        save_execution(&mut tx, &execution, &events).await?;
        tx.commit().await.map_err(sql_error)?;
        Ok((result, events))
    }

    async fn find_by_idempotency(&self, key: &str) -> Result<Option<ExecutionId>, EngineError> {
        sqlx::query_scalar("SELECT execution_id FROM idempotency_keys WHERE key = $1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .map_err(sql_error)
            .map(|value: Option<String>| value.map(ExecutionId::from))
    }

    async fn list(&self) -> Result<Vec<Execution>, EngineError> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT state_json FROM executions ORDER BY created_at ASC, id ASC")
                .fetch_all(&self.pool)
                .await
                .map_err(sql_error)?;
        rows.into_iter()
            .map(|json| parse_execution(&json))
            .collect()
    }

    async fn claim_next(
        &self,
        worker: &WorkerId,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Option<(Lease, Vec<ExecutionEvent>)>, EngineError> {
        let mut tx = self.pool.begin().await.map_err(sql_error)?;
        // Lock ONE candidate at a time. Locking a LIMIT 10 batch would lock
        // every ready row, so concurrent claimers on other replicas would
        // SKIP LOCKED past all of them and spuriously receive no work.
        let mut excluded: Vec<String> = Vec::new();
        loop {
            let candidate: Option<String> = sqlx::query_scalar(
                "SELECT id FROM executions
                 WHERE status = 'ready' AND paused = false AND NOT (id = ANY($1))
                 ORDER BY created_at ASC, id ASC
                 LIMIT 1
                 FOR UPDATE SKIP LOCKED",
            )
            .bind(&excluded)
            .fetch_optional(&mut *tx)
            .await
            .map_err(sql_error)?;
            let Some(id) = candidate else {
                break;
            };
            let execution_id = ExecutionId::from(id.clone());
            let state_json: Option<String> =
                sqlx::query_scalar("SELECT state_json FROM executions WHERE id = $1")
                    .bind(execution_id.as_str())
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(sql_error)?;
            let Some(json) = state_json else {
                excluded.push(id);
                continue;
            };
            let mut execution = parse_execution(&json)?;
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
                    save_execution(&mut tx, &execution, std::slice::from_ref(&event)).await?;
                    tx.commit().await.map_err(sql_error)?;
                    return Ok(Some((lease, vec![event])));
                }
                Err(EngineError::InvalidTransition(_) | EngineError::Conflict(_)) => {
                    excluded.push(id);
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        tx.commit().await.map_err(sql_error)?;
        Ok(None)
    }

    async fn delete(&self, id: &ExecutionId) -> Result<(), EngineError> {
        let mut tx = self.pool.begin().await.map_err(sql_error)?;
        for table in [
            "steps",
            "attempts",
            "waits",
            "signals",
            "events",
            "idempotency_keys",
        ] {
            let sql = format!("DELETE FROM {table} WHERE execution_id = $1");
            sqlx::query(&sql)
                .bind(id.as_str())
                .execute(&mut *tx)
                .await
                .map_err(sql_error)?;
        }
        sqlx::query("DELETE FROM executions WHERE id = $1")
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .map_err(sql_error)?;
        tx.commit().await.map_err(sql_error)
    }

    async fn put_contract(&self, contract: WorkloadContract) -> Result<(), EngineError> {
        let contract_json = serde_json::to_string(&contract).map_err(json_error)?;
        sqlx::query(
            "INSERT INTO workload_contracts (workload, version, contract_json)
             VALUES ($1, $2, $3)
             ON CONFLICT (workload, version) DO UPDATE SET
                contract_json = EXCLUDED.contract_json",
        )
        .bind(&contract.workload)
        .bind(&contract.version)
        .bind(contract_json)
        .execute(&self.pool)
        .await
        .map_err(sql_error)?;
        Ok(())
    }

    async fn get_contract(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, EngineError> {
        let contract_json: Option<String> = sqlx::query_scalar(
            "SELECT contract_json FROM workload_contracts WHERE workload = $1 AND version = $2",
        )
        .bind(workload)
        .bind(version)
        .fetch_optional(&self.pool)
        .await
        .map_err(sql_error)?;
        contract_json
            .map(|json| serde_json::from_str(&json).map_err(json_error))
            .transpose()
    }
}

/// Deserialize persisted execution state and migrate it to the current
/// schema version (pre-versioning records deserialize as version 0).
fn parse_execution(json: &str) -> Result<Execution, EngineError> {
    let mut execution: Execution = serde_json::from_str(json).map_err(json_error)?;
    execution.normalize_schema()?;
    Ok(execution)
}

async fn load_execution(pool: &PgPool, id: &ExecutionId) -> Result<Option<Execution>, EngineError> {
    let state_json: Option<String> =
        sqlx::query_scalar("SELECT state_json FROM executions WHERE id = $1")
            .bind(id.as_str())
            .fetch_optional(pool)
            .await
            .map_err(sql_error)?;
    state_json.map(|json| parse_execution(&json)).transpose()
}

async fn save_execution(
    tx: &mut Transaction<'_, Postgres>,
    execution: &Execution,
    events: &[ExecutionEvent],
) -> Result<(), EngineError> {
    let state_json = serde_json::to_string(execution).map_err(json_error)?;
    sqlx::query(
        "INSERT INTO executions
            (id, status, workload_name, workload_version, idempotency_key,
             created_at, updated_at, paused, state_json)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (id) DO UPDATE SET
            status = EXCLUDED.status,
            workload_name = EXCLUDED.workload_name,
            workload_version = EXCLUDED.workload_version,
            idempotency_key = EXCLUDED.idempotency_key,
            created_at = EXCLUDED.created_at,
            updated_at = EXCLUDED.updated_at,
            paused = EXCLUDED.paused,
            state_json = EXCLUDED.state_json",
    )
    .bind(execution.id.as_str())
    .bind(execution.status.to_string())
    .bind(&execution.workload.name)
    .bind(&execution.workload.version)
    .bind(execution.idempotency_key.as_deref())
    .bind(timestamp_i64(execution.created_at))
    .bind(timestamp_i64(execution.updated_at))
    .bind(execution.paused)
    .bind(state_json)
    .execute(&mut **tx)
    .await
    .map_err(sql_error)?;

    for step in execution.steps.values() {
        let record_json = serde_json::to_string(step).map_err(json_error)?;
        sqlx::query(
            "INSERT INTO steps (execution_id, step_key, kind, committed_at, record_json)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (execution_id, step_key) DO UPDATE SET
                kind = EXCLUDED.kind,
                committed_at = EXCLUDED.committed_at,
                record_json = EXCLUDED.record_json",
        )
        .bind(execution.id.as_str())
        .bind(step.key.as_str())
        .bind(step.kind.as_str())
        .bind(timestamp_i64(step.committed_at))
        .bind(record_json)
        .execute(&mut **tx)
        .await
        .map_err(sql_error)?;
    }

    for attempt in &execution.attempts {
        let record_json = serde_json::to_string(attempt).map_err(json_error)?;
        sqlx::query(
            "INSERT INTO attempts (execution_id, attempt_id, started_at, record_json)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (execution_id, attempt_id) DO UPDATE SET
                started_at = EXCLUDED.started_at,
                record_json = EXCLUDED.record_json",
        )
        .bind(execution.id.as_str())
        .bind(attempt.attempt_id.as_str())
        .bind(timestamp_i64(attempt.started_at))
        .bind(record_json)
        .execute(&mut **tx)
        .await
        .map_err(sql_error)?;
    }

    sqlx::query("DELETE FROM waits WHERE execution_id = $1")
        .bind(execution.id.as_str())
        .execute(&mut **tx)
        .await
        .map_err(sql_error)?;
    if let Some(wait) = &execution.wait {
        let wait_json = serde_json::to_string(wait).map_err(json_error)?;
        sqlx::query("INSERT INTO waits (execution_id, wait_id, wait_json) VALUES ($1, $2, $3)")
            .bind(execution.id.as_str())
            .bind(wait.id.as_str())
            .bind(wait_json)
            .execute(&mut **tx)
            .await
            .map_err(sql_error)?;
    }

    sqlx::query("DELETE FROM signals WHERE execution_id = $1")
        .bind(execution.id.as_str())
        .execute(&mut **tx)
        .await
        .map_err(sql_error)?;
    let mut signal_sequence = 0_i64;
    for (name, queue) in &execution.pending_signals {
        for (offset, payload) in queue.iter().enumerate() {
            let payload_json = serde_json::to_string(payload).map_err(json_error)?;
            sqlx::query(
                "INSERT INTO signals (execution_id, sequence, name, payload_json)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(execution.id.as_str())
            .bind(signal_sequence + i64::try_from(offset).unwrap_or(i64::MAX))
            .bind(name)
            .bind(payload_json)
            .execute(&mut **tx)
            .await
            .map_err(sql_error)?;
        }
        signal_sequence += i64::try_from(queue.len()).unwrap_or(i64::MAX);
    }

    if let Some(key) = execution.idempotency_key.as_deref() {
        let existing: Option<String> =
            sqlx::query_scalar("SELECT execution_id FROM idempotency_keys WHERE key = $1")
                .bind(key)
                .fetch_optional(&mut **tx)
                .await
                .map_err(sql_error)?;
        match existing {
            Some(existing) if existing != execution.id.as_str() => {
                return Err(EngineError::IdempotencyConflict);
            }
            Some(_) => {}
            None => {
                sqlx::query("INSERT INTO idempotency_keys (key, execution_id) VALUES ($1, $2)")
                    .bind(key)
                    .bind(execution.id.as_str())
                    .execute(&mut **tx)
                    .await
                    .map_err(sql_error)?;
            }
        }
    }

    let next_sequence: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence), 0) + 1 FROM events WHERE execution_id = $1",
    )
    .bind(execution.id.as_str())
    .fetch_one(&mut **tx)
    .await
    .map_err(sql_error)?;
    for (offset, event) in events.iter().enumerate() {
        let event_json = serde_json::to_string(event).map_err(json_error)?;
        sqlx::query(
            "INSERT INTO events (execution_id, sequence, at, event_json)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(execution.id.as_str())
        .bind(next_sequence + i64::try_from(offset).unwrap_or(i64::MAX))
        .bind(timestamp_i64(event_at(event)))
        .bind(event_json)
        .execute(&mut **tx)
        .await
        .map_err(sql_error)?;
    }

    Ok(())
}

fn event_at(event: &ExecutionEvent) -> Timestamp {
    match event {
        ExecutionEvent::Accepted { at, .. }
        | ExecutionEvent::Ready { at, .. }
        | ExecutionEvent::Leased { at, .. }
        | ExecutionEvent::Heartbeat { at, .. }
        | ExecutionEvent::StepCommitted { at, .. }
        | ExecutionEvent::WaitSuspended { at, .. }
        | ExecutionEvent::WaitResolved { at, .. }
        | ExecutionEvent::SignalQueued { at, .. }
        | ExecutionEvent::SignalDelivered { at, .. }
        | ExecutionEvent::RetryScheduled { at, .. }
        | ExecutionEvent::LeaseExpired { at, .. }
        | ExecutionEvent::Completed { at, .. }
        | ExecutionEvent::Failed { at, .. }
        | ExecutionEvent::Cancelled { at, .. }
        | ExecutionEvent::Paused { at, .. }
        | ExecutionEvent::Resumed { at, .. }
        | ExecutionEvent::VersionReassigned { at, .. }
        | ExecutionEvent::StateChanged { at, .. }
        | ExecutionEvent::StateDeleted { at, .. }
        | ExecutionEvent::BudgetExceeded { at, .. }
        | ExecutionEvent::WaitReminder { at, .. }
        | ExecutionEvent::WaitEscalated { at, .. } => *at,
    }
}

fn timestamp_i64(timestamp: Timestamp) -> i64 {
    i64::try_from(timestamp.as_millis()).unwrap_or(i64::MAX)
}

fn sql_error(error: sqlx::Error) -> EngineError {
    EngineError::Store(error.to_string())
}

fn json_error(error: serde_json::Error) -> EngineError {
    EngineError::Store(error.to_string())
}
