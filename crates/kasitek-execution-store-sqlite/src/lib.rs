//! SQLite store for KasiTek Execution.
//!
//! The aggregate is stored as JSON for atomic transitions, with normalized
//! derived tables for steps, attempts, waits, signals, events, and idempotency
//! keys. Every `insert`, `update`, and `claim_next` runs in one transaction, so
//! committed state and events cannot diverge.

use kasitek_execution_contracts::{
    EngineError, Execution, ExecutionEvent, ExecutionId, JsonValue, Lease, StepKey, Timestamp,
    Wait, WorkerId, WorkloadContract,
};
use kasitek_execution_core::Store;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

/// A durable SQLite-backed store.
pub struct SqliteStore {
    connection: std::sync::Mutex<Connection>,
}

impl SqliteStore {
    /// Open or create a database at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, EngineError> {
        let connection = Connection::open(path).map_err(store_error)?;
        Self::from_connection(connection)
    }

    /// Open an in-memory database. Useful for tests and ephemeral CLI runs.
    pub fn in_memory() -> Result<Self, EngineError> {
        let connection = Connection::open_in_memory().map_err(store_error)?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: Connection) -> Result<Self, EngineError> {
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(store_error)?;
        let _: String = connection
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .map_err(store_error)?;
        connection
            .execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")
            .map_err(store_error)?;
        migrate(&connection)?;
        Ok(Self {
            connection: std::sync::Mutex::new(connection),
        })
    }

    /// Read the events persisted for an execution.
    pub fn events(&self, id: &ExecutionId) -> Result<Vec<ExecutionEvent>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        let mut statement = connection
            .prepare("SELECT event_json FROM events WHERE execution_id = ?1 ORDER BY sequence ASC")
            .map_err(store_error)?;
        let rows = statement
            .query_map(params![id.as_str()], |row| row.get::<_, String>(0))
            .map_err(store_error)?;
        let mut events = Vec::new();
        for row in rows {
            let json = row.map_err(store_error)?;
            events.push(serde_json::from_str(&json).map_err(json_error)?);
        }
        Ok(events)
    }

    /// Purge terminal executions updated before `before`. Returns the row count.
    pub fn purge_terminal_before(&self, before: Timestamp) -> Result<usize, EngineError> {
        let mut connection = self.connection.lock().map_err(lock_error)?;
        let tx = connection.transaction().map_err(store_error)?;
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM executions
                 WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < ?1",
                params![timestamp_i64(before)],
                |row| row.get(0),
            )
            .map_err(store_error)?;
        for table in ["steps", "attempts", "waits", "signals", "events"] {
            tx.execute(
                &format!(
                    "DELETE FROM {table} WHERE execution_id IN
                     (SELECT id FROM executions
                      WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < ?1)"
                ),
                params![timestamp_i64(before)],
            )
            .map_err(store_error)?;
        }
        tx.execute(
            "DELETE FROM idempotency_keys WHERE execution_id IN
             (SELECT id FROM executions
              WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < ?1)",
            params![timestamp_i64(before)],
        )
        .map_err(store_error)?;
        tx.execute(
            "DELETE FROM executions
             WHERE status IN ('completed', 'failed', 'cancelled') AND updated_at < ?1",
            params![timestamp_i64(before)],
        )
        .map_err(store_error)?;
        tx.commit().map_err(store_error)?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }
}

#[async_trait::async_trait]
impl Store for SqliteStore {
    async fn insert(
        &self,
        execution: Execution,
        events: Vec<ExecutionEvent>,
    ) -> Result<(), EngineError> {
        let mut connection = self.connection.lock().map_err(lock_error)?;
        let tx = connection.transaction().map_err(store_error)?;
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM executions WHERE id = ?1",
                params![execution.id.as_str()],
                |_| Ok(true),
            )
            .optional()
            .map_err(store_error)?
            .unwrap_or(false);
        if exists {
            return Err(EngineError::Conflict(format!(
                "execution {} already exists",
                execution.id
            )));
        }
        save_execution(&tx, &execution, &events, &SaveBaseline::for_insert())?;
        tx.commit().map_err(store_error)?;
        Ok(())
    }

    async fn get(&self, id: &ExecutionId) -> Result<Option<Execution>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        load_execution(&connection, id)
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
        let mut connection = self.connection.lock().map_err(lock_error)?;
        let tx = connection.transaction().map_err(store_error)?;
        let (mut execution, event_seq) = load_execution_with_seq(&tx, id)?
            .ok_or_else(|| EngineError::NotFound(id.to_string()))?;
        let baseline = SaveBaseline::from_execution(&execution, event_seq);
        let (result, events) = update(&mut execution)?;
        save_execution(&tx, &execution, &events, &baseline)?;
        tx.commit().map_err(store_error)?;
        Ok((result, events))
    }

    async fn find_by_idempotency(&self, key: &str) -> Result<Option<ExecutionId>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        connection
            .query_row(
                "SELECT execution_id FROM idempotency_keys WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(store_error)
            .map(|value| value.map(ExecutionId::from))
    }

    async fn ping(&self) -> Result<(), EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        let _: i64 = connection
            .query_row("SELECT 1", [], |row| row.get(0))
            .map_err(store_error)?;
        Ok(())
    }

    async fn list(&self) -> Result<Vec<Execution>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        let mut statement = connection
            .prepare("SELECT state_json FROM executions ORDER BY created_at ASC, id ASC")
            .map_err(store_error)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(store_error)?;
        let mut executions = Vec::new();
        for row in rows {
            let json = row.map_err(store_error)?;
            executions.push(parse_execution(&json)?);
        }
        Ok(executions)
    }

    async fn list_due_ids(
        &self,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<ExecutionId>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        let mut statement = connection
            .prepare(
                "SELECT id FROM executions
                 WHERE paused = 0 AND next_wake_at IS NOT NULL AND next_wake_at <= ?1
                 ORDER BY next_wake_at ASC, id ASC
                 LIMIT ?2",
            )
            .map_err(store_error)?;
        let rows = statement
            .query_map(
                params![timestamp_i64(now), i64::try_from(limit).unwrap_or(i64::MAX)],
                |row| row.get::<_, String>(0),
            )
            .map_err(store_error)?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(ExecutionId::from(row.map_err(store_error)?));
        }
        Ok(ids)
    }

    async fn list_by_parent(&self, parent_id: &ExecutionId) -> Result<Vec<Execution>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        let mut statement = connection
            .prepare(
                "SELECT state_json FROM executions
                 WHERE parent_id = ?1
                 ORDER BY created_at ASC, id ASC",
            )
            .map_err(store_error)?;
        let rows = statement
            .query_map(params![parent_id.as_str()], |row| row.get::<_, String>(0))
            .map_err(store_error)?;
        let mut executions = Vec::new();
        for row in rows {
            let json = row.map_err(store_error)?;
            executions.push(parse_execution(&json)?);
        }
        Ok(executions)
    }

    async fn list_active_by_workload(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Vec<Execution>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        let mut statement = connection
            .prepare(
                "SELECT state_json FROM executions
                 WHERE status NOT IN ('completed', 'failed', 'cancelled')
                   AND workload_name = ?1
                   AND workload_version = ?2
                 ORDER BY created_at ASC, id ASC",
            )
            .map_err(store_error)?;
        let rows = statement
            .query_map(params![workload, version], |row| row.get::<_, String>(0))
            .map_err(store_error)?;
        let mut executions = Vec::new();
        for row in rows {
            let json = row.map_err(store_error)?;
            executions.push(parse_execution(&json)?);
        }
        Ok(executions)
    }

    async fn claim_next(
        &self,
        worker: &WorkerId,
        now: Timestamp,
        lease_ms: u64,
    ) -> Result<Option<(Lease, Vec<ExecutionEvent>)>, EngineError> {
        let mut connection = self.connection.lock().map_err(lock_error)?;
        let tx = connection.transaction().map_err(store_error)?;
        let candidates: Vec<(String, i64)> = {
            let mut statement = tx
                .prepare(
                    "SELECT state_json, event_seq FROM executions
                     WHERE status = 'ready' AND paused = 0
                     ORDER BY created_at ASC, id ASC LIMIT 10",
                )
                .map_err(store_error)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(store_error)?;
            let mut items = Vec::new();
            for row in rows {
                items.push(row.map_err(store_error)?);
            }
            items
        };

        for (json, event_seq) in candidates {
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
                    save_execution(&tx, &execution, std::slice::from_ref(&event), &baseline)?;
                    tx.commit().map_err(store_error)?;
                    return Ok(Some((lease, vec![event])));
                }
                Err(EngineError::InvalidTransition(_) | EngineError::Conflict(_)) => continue,
                Err(error) => return Err(error),
            }
        }
        tx.commit().map_err(store_error)?;
        Ok(None)
    }

    async fn delete(&self, id: &ExecutionId) -> Result<(), EngineError> {
        let mut connection = self.connection.lock().map_err(lock_error)?;
        let tx = connection.transaction().map_err(store_error)?;
        for table in [
            "steps",
            "attempts",
            "waits",
            "signals",
            "events",
            "idempotency_keys",
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE execution_id = ?1"),
                params![id.as_str()],
            )
            .map_err(store_error)?;
        }
        tx.execute("DELETE FROM executions WHERE id = ?1", params![id.as_str()])
            .map_err(store_error)?;
        tx.commit().map_err(store_error)
    }

    async fn put_contract(&self, contract: WorkloadContract) -> Result<(), EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        let contract_json = serde_json::to_string(&contract).map_err(json_error)?;
        connection
            .execute(
                "INSERT INTO workload_contracts (workload, version, contract_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(workload, version) DO UPDATE SET
                    contract_json = excluded.contract_json",
                params![contract.workload, contract.version, contract_json],
            )
            .map_err(store_error)?;
        Ok(())
    }

    async fn get_contract(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, EngineError> {
        let connection = self.connection.lock().map_err(lock_error)?;
        connection
            .query_row(
                "SELECT contract_json FROM workload_contracts WHERE workload = ?1 AND version = ?2",
                params![workload, version],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(store_error)?
            .map(|json| serde_json::from_str(&json).map_err(json_error))
            .transpose()
    }
}

fn migrate(connection: &Connection) -> Result<(), EngineError> {
    connection
        .execute_batch(
            "
            CREATE TABLE IF NOT EXISTS executions (
                id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                workload_name TEXT NOT NULL,
                workload_version TEXT NOT NULL,
                idempotency_key TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                paused INTEGER NOT NULL,
                next_wake_at INTEGER,
                parent_id TEXT,
                event_seq INTEGER NOT NULL DEFAULT 0,
                state_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_executions_ready
                ON executions(status, paused, created_at);
            CREATE TABLE IF NOT EXISTS steps (
                execution_id TEXT NOT NULL,
                step_key TEXT NOT NULL,
                kind TEXT NOT NULL,
                committed_at INTEGER NOT NULL,
                record_json TEXT NOT NULL,
                PRIMARY KEY (execution_id, step_key)
            );
            CREATE TABLE IF NOT EXISTS attempts (
                execution_id TEXT NOT NULL,
                attempt_id TEXT NOT NULL,
                started_at INTEGER NOT NULL,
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
                sequence INTEGER NOT NULL,
                name TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                PRIMARY KEY (execution_id, sequence)
            );
            CREATE TABLE IF NOT EXISTS events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                execution_id TEXT NOT NULL,
                sequence INTEGER NOT NULL,
                at INTEGER NOT NULL,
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
            ",
        )
        .map_err(store_error)?;

    let existing_columns: HashSet<String> = {
        let mut statement = connection
            .prepare("PRAGMA table_info(executions)")
            .map_err(store_error)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(store_error)?;
        let mut cols = HashSet::new();
        for row in rows {
            cols.insert(row.map_err(store_error)?);
        }
        cols
    };

    if !existing_columns.contains("next_wake_at") {
        connection
            .execute("ALTER TABLE executions ADD COLUMN next_wake_at INTEGER", [])
            .map_err(store_error)?;
    }
    if !existing_columns.contains("parent_id") {
        connection
            .execute("ALTER TABLE executions ADD COLUMN parent_id TEXT", [])
            .map_err(store_error)?;
    }
    if !existing_columns.contains("event_seq") {
        connection
            .execute(
                "ALTER TABLE executions ADD COLUMN event_seq INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(store_error)?;
    }

    connection
        .execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_executions_due
                ON executions(next_wake_at)
                WHERE paused = 0 AND next_wake_at IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_executions_ready_partial
                ON executions(created_at, id)
                WHERE status = 'ready' AND paused = 0;
            CREATE INDEX IF NOT EXISTS idx_executions_parent
                ON executions(parent_id)
                WHERE parent_id IS NOT NULL;
            ",
        )
        .map_err(store_error)?;

    connection
        .execute(
            "UPDATE executions
             SET event_seq = COALESCE(
                 (SELECT MAX(ev.sequence) FROM events ev WHERE ev.execution_id = executions.id),
                 0
             )
             WHERE event_seq = 0
               AND EXISTS (SELECT 1 FROM events ev WHERE ev.execution_id = executions.id)",
            [],
        )
        .map_err(store_error)?;

    let to_backfill: Vec<(String, String, Option<String>, Option<i64>)> = {
        let mut statement = connection
            .prepare(
                "SELECT id, state_json, parent_id, next_wake_at FROM executions
                 WHERE (status NOT IN ('completed', 'failed', 'cancelled')
                        AND paused = 0 AND next_wake_at IS NULL)
                    OR parent_id IS NULL",
            )
            .map_err(store_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            })
            .map_err(store_error)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(store_error)?);
        }
        items
    };

    for (id, state_json, existing_parent, existing_wake) in to_backfill {
        let execution = parse_execution(&state_json)?;
        let parent_id = existing_parent.or_else(|| {
            execution
                .parent_id
                .as_ref()
                .map(|parent| parent.as_str().to_owned())
        });
        let next_wake_at = existing_wake.or_else(|| execution.next_wake_at().map(timestamp_i64));
        if parent_id.is_some() || next_wake_at.is_some() {
            connection
                .execute(
                    "UPDATE executions SET parent_id = ?2, next_wake_at = ?3 WHERE id = ?1",
                    params![id, parent_id, next_wake_at],
                )
                .map_err(store_error)?;
        }
    }

    Ok(())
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

fn save_execution(
    tx: &Transaction<'_>,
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
    tx.execute(
        "INSERT INTO executions
            (id, status, workload_name, workload_version, idempotency_key,
             created_at, updated_at, paused, next_wake_at, parent_id, event_seq, state_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            status = excluded.status,
            workload_name = excluded.workload_name,
            workload_version = excluded.workload_version,
            idempotency_key = excluded.idempotency_key,
            created_at = excluded.created_at,
            updated_at = excluded.updated_at,
            paused = excluded.paused,
            next_wake_at = excluded.next_wake_at,
            parent_id = excluded.parent_id,
            event_seq = excluded.event_seq,
            state_json = excluded.state_json",
        params![
            execution.id.as_str(),
            execution.status.to_string(),
            execution.workload.name,
            execution.workload.version,
            execution.idempotency_key,
            timestamp_i64(execution.created_at),
            timestamp_i64(execution.updated_at),
            if execution.paused { 1_i64 } else { 0_i64 },
            next_wake_at,
            parent_id,
            new_event_seq,
            state_json,
        ],
    )
    .map_err(store_error)?;

    // Committed steps are immutable; insert only newly added keys.
    for step in execution.steps.values() {
        if baseline.existing_step_keys.contains(&step.key) {
            continue;
        }
        let record_json = serde_json::to_string(step).map_err(json_error)?;
        tx.execute(
            "INSERT INTO steps (execution_id, step_key, kind, committed_at, record_json)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(execution_id, step_key) DO NOTHING",
            params![
                execution.id.as_str(),
                step.key.as_str(),
                step.kind.as_str(),
                timestamp_i64(step.committed_at),
                record_json,
            ],
        )
        .map_err(store_error)?;
    }

    // Attempt history is append-only; insert only newly appended records.
    for attempt in execution
        .attempts
        .iter()
        .skip(baseline.existing_attempts_len)
    {
        let record_json = serde_json::to_string(attempt).map_err(json_error)?;
        tx.execute(
            "INSERT INTO attempts (execution_id, attempt_id, started_at, record_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(execution_id, attempt_id) DO NOTHING",
            params![
                execution.id.as_str(),
                attempt.attempt_id.as_str(),
                timestamp_i64(attempt.started_at),
                record_json,
            ],
        )
        .map_err(store_error)?;
    }

    if (baseline.is_insert && execution.wait.is_some())
        || (!baseline.is_insert && execution.wait != baseline.prev_wait)
    {
        if !baseline.is_insert {
            tx.execute(
                "DELETE FROM waits WHERE execution_id = ?1",
                params![execution.id.as_str()],
            )
            .map_err(store_error)?;
        }
        if let Some(wait) = &execution.wait {
            let wait_json = serde_json::to_string(wait).map_err(json_error)?;
            tx.execute(
                "INSERT INTO waits (execution_id, wait_id, wait_json) VALUES (?1, ?2, ?3)",
                params![execution.id.as_str(), wait.id.as_str(), wait_json],
            )
            .map_err(store_error)?;
        }
    }

    if (baseline.is_insert && !execution.pending_signals.is_empty())
        || (!baseline.is_insert && execution.pending_signals != baseline.prev_signals)
    {
        if !baseline.is_insert {
            tx.execute(
                "DELETE FROM signals WHERE execution_id = ?1",
                params![execution.id.as_str()],
            )
            .map_err(store_error)?;
        }
        let mut signal_sequence = 0_i64;
        for (name, queue) in &execution.pending_signals {
            for (offset, payload) in queue.iter().enumerate() {
                let payload_json = serde_json::to_string(payload).map_err(json_error)?;
                tx.execute(
                    "INSERT INTO signals (execution_id, sequence, name, payload_json)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        execution.id.as_str(),
                        signal_sequence + i64::try_from(offset).unwrap_or(i64::MAX),
                        name,
                        payload_json
                    ],
                )
                .map_err(store_error)?;
            }
            signal_sequence += i64::try_from(queue.len()).unwrap_or(i64::MAX);
        }
    }

    if execution.idempotency_key != baseline.prev_idempotency_key {
        if let Some(key) = execution.idempotency_key.as_deref() {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT execution_id FROM idempotency_keys WHERE key = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(store_error)?;
            match existing {
                Some(existing) if existing != execution.id.as_str() => {
                    return Err(EngineError::IdempotencyConflict);
                }
                Some(_) => {}
                None => {
                    tx.execute(
                        "INSERT INTO idempotency_keys (key, execution_id) VALUES (?1, ?2)",
                        params![key, execution.id.as_str()],
                    )
                    .map_err(store_error)?;
                }
            }
        }
    }

    let next_sequence = baseline.event_seq.saturating_add(1);
    for (offset, event) in events.iter().enumerate() {
        let event_json = serde_json::to_string(event).map_err(json_error)?;
        tx.execute(
            "INSERT INTO events (execution_id, sequence, at, event_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                execution.id.as_str(),
                next_sequence + i64::try_from(offset).unwrap_or(i64::MAX),
                timestamp_i64(event_at(event)),
                event_json
            ],
        )
        .map_err(store_error)?;
    }

    Ok(())
}

/// Deserialize persisted execution state and migrate it to the current
/// schema version (pre-versioning records deserialize as version 0).
fn parse_execution(json: &str) -> Result<Execution, EngineError> {
    let mut execution: Execution = serde_json::from_str(json).map_err(json_error)?;
    execution.normalize_schema()?;
    Ok(execution)
}

fn load_execution(
    connection: &Connection,
    id: &ExecutionId,
) -> Result<Option<Execution>, EngineError> {
    connection
        .query_row(
            "SELECT state_json FROM executions WHERE id = ?1",
            params![id.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(store_error)?
        .map(|json| parse_execution(&json))
        .transpose()
}

fn load_execution_with_seq(
    connection: &Connection,
    id: &ExecutionId,
) -> Result<Option<(Execution, i64)>, EngineError> {
    connection
        .query_row(
            "SELECT state_json, event_seq FROM executions WHERE id = ?1",
            params![id.as_str()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(store_error)?
        .map(|(json, seq)| Ok((parse_execution(&json)?, seq)))
        .transpose()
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

fn store_error(error: rusqlite::Error) -> EngineError {
    EngineError::Store(error.to_string())
}

fn lock_error<T>(_error: std::sync::PoisonError<T>) -> EngineError {
    EngineError::Store("sqlite connection lock poisoned".to_owned())
}

fn json_error(error: serde_json::Error) -> EngineError {
    EngineError::Store(error.to_string())
}
