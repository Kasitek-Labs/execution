//! PostgreSQL store for KasiTek Execution.
//!
//! Uses one row per execution for the aggregate and normalized derived tables
//! for steps, attempts, waits, signals, events, and idempotency keys. Every
//! operation runs in a transaction; `claim_next` uses `FOR UPDATE SKIP LOCKED`.

use async_trait::async_trait;
use kasitek_execution_contracts::{
    EngineError, Execution, ExecutionEvent, ExecutionId, ExecutionStatus, JsonValue, Lease,
    StepKey, Timestamp, Wait, WorkerId, WorkloadContract,
};
use kasitek_execution_core::Store;
use sqlx::postgres::{PgListener, PgPool, PgPoolOptions, Postgres};
use sqlx::Transaction;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

/// PostgreSQL `LISTEN`/`NOTIFY` channel signaled whenever an execution becomes ready.
pub const READY_NOTIFY_CHANNEL: &str = "execution_ready";
/// Advisory lock key guarding the background ticker across replicas.
pub const TICK_LOCK_KEY: i64 = 4_815_162_343;
/// Advisory lock key guarding the background retention purge across replicas.
pub const PURGE_LOCK_KEY: i64 = 4_815_162_344;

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
    next_wake_at BIGINT,
    parent_id TEXT,
    event_seq BIGINT NOT NULL DEFAULT 0,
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
        let result = self.run_migrations(&mut connection).await;
        let unlock = sqlx::query("SELECT pg_advisory_unlock(4815162342)")
            .execute(&mut *connection)
            .await;
        result?;
        unlock.map_err(sql_error)?;
        Ok(())
    }

    async fn run_migrations(
        &self,
        connection: &mut sqlx::pool::PoolConnection<Postgres>,
    ) -> Result<(), EngineError> {
        sqlx::raw_sql(SCHEMA)
            .execute(&mut **connection)
            .await
            .map_err(sql_error)?;
        sqlx::raw_sql(
            r#"
            ALTER TABLE executions ADD COLUMN IF NOT EXISTS next_wake_at BIGINT;
            ALTER TABLE executions ADD COLUMN IF NOT EXISTS parent_id TEXT;
            ALTER TABLE executions ADD COLUMN IF NOT EXISTS event_seq BIGINT NOT NULL DEFAULT 0;
            CREATE INDEX IF NOT EXISTS idx_executions_due
                ON executions(next_wake_at)
                WHERE paused = false AND next_wake_at IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_executions_ready_partial
                ON executions(created_at, id)
                WHERE status = 'ready' AND paused = false;
            CREATE INDEX IF NOT EXISTS idx_executions_parent
                ON executions(parent_id)
                WHERE parent_id IS NOT NULL;
            "#,
        )
        .execute(&mut **connection)
        .await
        .map_err(sql_error)?;

        sqlx::query(
            "UPDATE executions e
             SET event_seq = COALESCE(
                 (SELECT MAX(ev.sequence) FROM events ev WHERE ev.execution_id = e.id),
                 0
             )
             WHERE e.event_seq = 0
               AND EXISTS (SELECT 1 FROM events ev WHERE ev.execution_id = e.id)",
        )
        .execute(&mut **connection)
        .await
        .map_err(sql_error)?;

        sqlx::query(
            "UPDATE executions
             SET parent_id = state_json::jsonb->>'parent_id'
             WHERE parent_id IS NULL
               AND (state_json::jsonb->>'parent_id') IS NOT NULL",
        )
        .execute(&mut **connection)
        .await
        .map_err(sql_error)?;

        let active_rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, state_json FROM executions
             WHERE status NOT IN ('completed', 'failed', 'cancelled')
               AND paused = false
               AND next_wake_at IS NULL",
        )
        .fetch_all(&mut **connection)
        .await
        .map_err(sql_error)?;
        for (id, state_json) in active_rows {
            let execution = parse_execution(&state_json)?;
            if let Some(wake_at) = execution.next_wake_at() {
                sqlx::query("UPDATE executions SET next_wake_at = $2 WHERE id = $1")
                    .bind(&id)
                    .bind(timestamp_i64(wake_at))
                    .execute(&mut **connection)
                    .await
                    .map_err(sql_error)?;
            }
        }
        Ok(())
    }

    /// Spawn a background `LISTEN execution_ready` task that wakes `notify`.
    pub fn spawn_ready_listener(&self, notify: Arc<Notify>) -> tokio::task::JoinHandle<()> {
        let pool = self.pool.clone();
        tokio::spawn(async move {
            let mut backoff = Duration::from_millis(500);
            loop {
                match PgListener::connect_with(&pool).await {
                    Ok(mut listener) => {
                        if listener.listen(READY_NOTIFY_CHANNEL).await.is_err() {
                            tokio::time::sleep(backoff).await;
                            backoff = (backoff * 2).min(Duration::from_secs(5));
                            continue;
                        }
                        backoff = Duration::from_millis(500);
                        // Wake waiters after (re)connect in case a notify fired while disconnected.
                        notify.notify_waiters();
                        while listener.recv().await.is_ok() {
                            notify.notify_waiters();
                        }
                    }
                    Err(_) => {
                        tokio::time::sleep(backoff).await;
                        backoff = (backoff * 2).min(Duration::from_secs(5));
                    }
                }
            }
        })
    }

    /// Run `work` while holding a session-level PostgreSQL advisory lock.
    ///
    /// Returns `Ok(None)` immediately if another replica holds the lock.
    pub async fn try_with_advisory_lock<F, Fut, T>(
        &self,
        lock_key: i64,
        work: F,
    ) -> Result<Option<T>, EngineError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, EngineError>>,
    {
        let mut connection = self.pool.acquire().await.map_err(sql_error)?;
        let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(lock_key)
            .fetch_one(&mut *connection)
            .await
            .map_err(sql_error)?;
        if !acquired {
            return Ok(None);
        }
        let result = work().await;
        let unlock = sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(lock_key)
            .execute(&mut *connection)
            .await;
        let value = result?;
        unlock.map_err(sql_error)?;
        Ok(Some(value))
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
        save_execution(&mut tx, &execution, &events, &SaveBaseline::for_insert()).await?;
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
        let row: Option<(String, i64)> =
            sqlx::query_as("SELECT state_json, event_seq FROM executions WHERE id = $1 FOR UPDATE")
                .bind(id.as_str())
                .fetch_optional(&mut *tx)
                .await
                .map_err(sql_error)?;
        let Some((state_json, event_seq)) = row else {
            return Err(EngineError::NotFound(id.to_string()));
        };
        let mut execution = parse_execution(&state_json)?;
        let baseline = SaveBaseline::from_execution(&execution, event_seq);
        let (result, events) = update(&mut execution)?;
        save_execution(&mut tx, &execution, &events, &baseline).await?;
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

    async fn ping(&self) -> Result<(), EngineError> {
        let _: i32 = sqlx::query_scalar("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .map_err(sql_error)?;
        Ok(())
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

    async fn list_due_ids(
        &self,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<ExecutionId>, EngineError> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM executions
             WHERE paused = false AND next_wake_at IS NOT NULL AND next_wake_at <= $1
             ORDER BY next_wake_at ASC, id ASC
             LIMIT $2",
        )
        .bind(timestamp_i64(now))
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await
        .map_err(sql_error)?;
        Ok(ids.into_iter().map(ExecutionId::from).collect())
    }

    async fn list_by_parent(&self, parent_id: &ExecutionId) -> Result<Vec<Execution>, EngineError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT state_json FROM executions
             WHERE parent_id = $1
             ORDER BY created_at ASC, id ASC",
        )
        .bind(parent_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(sql_error)?;
        rows.into_iter()
            .map(|json| parse_execution(&json))
            .collect()
    }

    async fn list_active_by_workload(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Vec<Execution>, EngineError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT state_json FROM executions
             WHERE status NOT IN ('completed', 'failed', 'cancelled')
               AND workload_name = $1
               AND workload_version = $2
             ORDER BY created_at ASC, id ASC",
        )
        .bind(workload)
        .bind(version)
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
            let candidate: Option<(String, String, i64)> = sqlx::query_as(
                "SELECT id, state_json, event_seq FROM executions
                 WHERE status = 'ready' AND paused = false AND NOT (id = ANY($1))
                 ORDER BY created_at ASC, id ASC
                 LIMIT 1
                 FOR UPDATE SKIP LOCKED",
            )
            .bind(&excluded)
            .fetch_optional(&mut *tx)
            .await
            .map_err(sql_error)?;
            let Some((id, json, event_seq)) = candidate else {
                break;
            };
            let mut execution = parse_execution(&json)?;
            let baseline = SaveBaseline::from_execution(&execution, event_seq);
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
                    save_execution(&mut tx, &execution, std::slice::from_ref(&event), &baseline)
                        .await?;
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

struct SaveBaseline {
    is_insert: bool,
    event_seq: i64,
    existing_step_keys: HashSet<StepKey>,
    existing_attempts_len: usize,
    prev_wait: Option<Wait>,
    prev_signals: BTreeMap<String, VecDeque<JsonValue>>,
    prev_idempotency_key: Option<String>,
}

impl SaveBaseline {
    fn for_insert() -> Self {
        Self {
            is_insert: true,
            event_seq: 0,
            existing_step_keys: HashSet::new(),
            existing_attempts_len: 0,
            prev_wait: None,
            prev_signals: BTreeMap::new(),
            prev_idempotency_key: None,
        }
    }

    fn from_execution(execution: &Execution, event_seq: i64) -> Self {
        Self {
            is_insert: false,
            event_seq,
            existing_step_keys: execution.steps.keys().cloned().collect(),
            existing_attempts_len: execution.attempts.len(),
            prev_wait: execution.wait.clone(),
            prev_signals: execution.pending_signals.clone(),
            prev_idempotency_key: execution.idempotency_key.clone(),
        }
    }
}

async fn save_execution(
    tx: &mut Transaction<'_, Postgres>,
    execution: &Execution,
    events: &[ExecutionEvent],
    baseline: &SaveBaseline,
) -> Result<(), EngineError> {
    let state_json = serde_json::to_string(execution).map_err(json_error)?;
    let next_wake_at = execution.next_wake_at().map(timestamp_i64);
    let parent_id = execution.parent_id.as_ref().map(ExecutionId::as_str);
    let new_event_seq = baseline
        .event_seq
        .saturating_add(i64::try_from(events.len()).unwrap_or(i64::MAX));
    sqlx::query(
        "INSERT INTO executions
            (id, status, workload_name, workload_version, idempotency_key,
             created_at, updated_at, paused, next_wake_at, parent_id, event_seq, state_json)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
         ON CONFLICT (id) DO UPDATE SET
            status = EXCLUDED.status,
            workload_name = EXCLUDED.workload_name,
            workload_version = EXCLUDED.workload_version,
            idempotency_key = EXCLUDED.idempotency_key,
            created_at = EXCLUDED.created_at,
            updated_at = EXCLUDED.updated_at,
            paused = EXCLUDED.paused,
            next_wake_at = EXCLUDED.next_wake_at,
            parent_id = EXCLUDED.parent_id,
            event_seq = EXCLUDED.event_seq,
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
    .bind(next_wake_at)
    .bind(parent_id)
    .bind(new_event_seq)
    .bind(state_json)
    .execute(&mut **tx)
    .await
    .map_err(sql_error)?;

    // Committed steps are immutable; insert only newly added keys.
    for step in execution.steps.values() {
        if baseline.existing_step_keys.contains(&step.key) {
            continue;
        }
        let record_json = serde_json::to_string(step).map_err(json_error)?;
        sqlx::query(
            "INSERT INTO steps (execution_id, step_key, kind, committed_at, record_json)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (execution_id, step_key) DO NOTHING",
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

    // Attempt history is append-only; insert only newly appended records.
    for attempt in execution
        .attempts
        .iter()
        .skip(baseline.existing_attempts_len)
    {
        let record_json = serde_json::to_string(attempt).map_err(json_error)?;
        sqlx::query(
            "INSERT INTO attempts (execution_id, attempt_id, started_at, record_json)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (execution_id, attempt_id) DO NOTHING",
        )
        .bind(execution.id.as_str())
        .bind(attempt.attempt_id.as_str())
        .bind(timestamp_i64(attempt.started_at))
        .bind(record_json)
        .execute(&mut **tx)
        .await
        .map_err(sql_error)?;
    }

    if (baseline.is_insert && execution.wait.is_some())
        || (!baseline.is_insert && execution.wait != baseline.prev_wait)
    {
        if !baseline.is_insert {
            sqlx::query("DELETE FROM waits WHERE execution_id = $1")
                .bind(execution.id.as_str())
                .execute(&mut **tx)
                .await
                .map_err(sql_error)?;
        }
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
    }

    if (baseline.is_insert && !execution.pending_signals.is_empty())
        || (!baseline.is_insert && execution.pending_signals != baseline.prev_signals)
    {
        if !baseline.is_insert {
            sqlx::query("DELETE FROM signals WHERE execution_id = $1")
                .bind(execution.id.as_str())
                .execute(&mut **tx)
                .await
                .map_err(sql_error)?;
        }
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
    }

    if execution.idempotency_key != baseline.prev_idempotency_key {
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
    }

    let next_sequence = baseline.event_seq.saturating_add(1);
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

    if execution.status == ExecutionStatus::Ready && !execution.paused {
        sqlx::query("SELECT pg_notify($1, '')")
            .bind(READY_NOTIFY_CHANNEL)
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
