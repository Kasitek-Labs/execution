//! HTTP server and worker protocol for KasiTek Execution.
//!
//! V1 is single-tenant per deployment, authenticated with a bearer token and an
//! explicit `x-tenant-id` header. Executions, worker leases, and events all go
//! through the same engine instance and SQLite or PostgreSQL store.

pub mod payload;
pub mod telemetry;

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream;
use hmac::{Hmac, KeyInit, Mac};
use kasitek_execution_contracts::{
    negotiate_protocol, Budget, DeployImpact, EngineError, Execution, ExecutionError,
    ExecutionEvent, ExecutionId, ExecutionStatus, JsonValue, Lease, ProtocolInfo, StepContract,
    StepInput, StepKey, StepKind, SubmitExecution, SuspendOutcome, Timestamp, WaitId, WaitKind,
    WaitResolution, WorkerId, WorkloadContract,
};
use kasitek_execution_core::{Clock, Engine, Store, SystemClock};
use kasitek_execution_store_postgres::{PgStore, PURGE_LOCK_KEY, TICK_LOCK_KEY};
use kasitek_execution_store_sqlite::SqliteStore;
use payload::PayloadCodec;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tower::limit::ConcurrencyLimitLayer;

/// Store selected by the server binary.
pub enum ServerStore {
    Sqlite(SqliteStore),
    Postgres(PgStore),
}

impl ServerStore {
    /// Read persisted events for one execution.
    pub async fn events(&self, id: &ExecutionId) -> Result<Vec<ExecutionEvent>, EngineError> {
        match self {
            Self::Sqlite(store) => store.events(id),
            Self::Postgres(store) => store.events(id).await,
        }
    }

    /// Purge terminal executions older than `before`.
    pub async fn purge_terminal_before(
        &self,
        before: kasitek_execution_contracts::Timestamp,
    ) -> Result<u64, EngineError> {
        match self {
            Self::Sqlite(store) => store
                .purge_terminal_before(before)
                .map(|count| u64::try_from(count).unwrap_or(u64::MAX)),
            Self::Postgres(store) => store.purge_terminal_before(before).await,
        }
    }

    /// Spawn a background `LISTEN execution_ready` task when backed by PostgreSQL.
    pub fn spawn_ready_listener(&self, notify: Arc<Notify>) -> Option<tokio::task::JoinHandle<()>> {
        match self {
            Self::Sqlite(_) => None,
            Self::Postgres(store) => Some(store.spawn_ready_listener(notify)),
        }
    }

    /// Run `work` while holding a distributed advisory lock when backed by PostgreSQL.
    pub async fn try_with_advisory_lock<F, Fut, T>(
        &self,
        lock_key: i64,
        work: F,
    ) -> Result<Option<T>, EngineError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, EngineError>>,
    {
        match self {
            Self::Sqlite(_) => work().await.map(Some),
            Self::Postgres(store) => store.try_with_advisory_lock(lock_key, work).await,
        }
    }
}

#[async_trait::async_trait]
impl Store for ServerStore {
    async fn insert(
        &self,
        execution: Execution,
        events: Vec<ExecutionEvent>,
    ) -> Result<(), EngineError> {
        match self {
            Self::Sqlite(store) => store.insert(execution, events).await,
            Self::Postgres(store) => store.insert(execution, events).await,
        }
    }

    async fn get(&self, id: &ExecutionId) -> Result<Option<Execution>, EngineError> {
        match self {
            Self::Sqlite(store) => store.get(id).await,
            Self::Postgres(store) => store.get(id).await,
        }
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
        match self {
            Self::Sqlite(store) => store.update(id, update).await,
            Self::Postgres(store) => store.update(id, update).await,
        }
    }

    async fn find_by_idempotency(&self, key: &str) -> Result<Option<ExecutionId>, EngineError> {
        match self {
            Self::Sqlite(store) => store.find_by_idempotency(key).await,
            Self::Postgres(store) => store.find_by_idempotency(key).await,
        }
    }

    async fn ping(&self) -> Result<(), EngineError> {
        match self {
            Self::Sqlite(store) => store.ping().await,
            Self::Postgres(store) => store.ping().await,
        }
    }

    async fn list(&self) -> Result<Vec<Execution>, EngineError> {
        match self {
            Self::Sqlite(store) => store.list().await,
            Self::Postgres(store) => store.list().await,
        }
    }

    async fn list_due_ids(
        &self,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<ExecutionId>, EngineError> {
        match self {
            Self::Sqlite(store) => store.list_due_ids(now, limit).await,
            Self::Postgres(store) => store.list_due_ids(now, limit).await,
        }
    }

    async fn list_by_parent(&self, parent_id: &ExecutionId) -> Result<Vec<Execution>, EngineError> {
        match self {
            Self::Sqlite(store) => store.list_by_parent(parent_id).await,
            Self::Postgres(store) => store.list_by_parent(parent_id).await,
        }
    }

    async fn list_active_by_workload(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Vec<Execution>, EngineError> {
        match self {
            Self::Sqlite(store) => store.list_active_by_workload(workload, version).await,
            Self::Postgres(store) => store.list_active_by_workload(workload, version).await,
        }
    }

    async fn claim_next(
        &self,
        worker: &WorkerId,
        now: kasitek_execution_contracts::Timestamp,
        lease_ms: u64,
    ) -> Result<Option<(Lease, Vec<ExecutionEvent>)>, EngineError> {
        match self {
            Self::Sqlite(store) => store.claim_next(worker, now, lease_ms).await,
            Self::Postgres(store) => store.claim_next(worker, now, lease_ms).await,
        }
    }

    async fn delete(&self, id: &ExecutionId) -> Result<(), EngineError> {
        match self {
            Self::Sqlite(store) => store.delete(id).await,
            Self::Postgres(store) => store.delete(id).await,
        }
    }

    async fn put_contract(&self, contract: WorkloadContract) -> Result<(), EngineError> {
        match self {
            Self::Sqlite(store) => store.put_contract(contract).await,
            Self::Postgres(store) => store.put_contract(contract).await,
        }
    }

    async fn get_contract(
        &self,
        workload: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, EngineError> {
        match self {
            Self::Sqlite(store) => store.get_contract(workload, version).await,
            Self::Postgres(store) => store.get_contract(workload, version).await,
        }
    }
}

/// Server configuration.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// If set, callers must send `Authorization: Bearer <token>`.
    pub auth_token: Option<String>,
    /// If non-empty, callers must send a matching `x-tenant-id` header.
    pub tenant_id: String,
    /// If set, worker endpoints require an HMAC signature.
    pub worker_secret: Option<String>,
    /// Optional 32-byte AES-256-GCM key, hex encoded.
    pub tenant_key: Option<String>,
    /// Optional keyring spec `kid:hex,kid:hex` for payload encryption.
    /// Takes precedence over `tenant_key` when set.
    pub tenant_keys: Option<String>,
    /// Active key id within `tenant_keys` used for new encryptions.
    pub tenant_active_key_id: Option<String>,
    /// Extra redaction regexes applied to ingress payloads.
    pub redact_patterns: Vec<String>,
    /// Process-wide authorized requests per minute. `0` disables the limit.
    pub rate_limit_per_minute: u32,
    /// Built-in ticker interval in milliseconds. `0` disables the background ticker.
    pub tick_interval_ms: u64,
    /// Hourly retention purge cutoff in days for terminal executions. `0` disables purging.
    pub purge_retention_days: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            auth_token: None,
            tenant_id: "default".to_owned(),
            worker_secret: None,
            tenant_key: None,
            tenant_keys: None,
            tenant_active_key_id: None,
            redact_patterns: Vec::new(),
            rate_limit_per_minute: 600,
            tick_interval_ms: 0,
            purge_retention_days: 0,
        }
    }
}

struct BackgroundTasks(Vec<tokio::task::JoinHandle<()>>);

impl Drop for BackgroundTasks {
    fn drop(&mut self) {
        for handle in &self.0 {
            handle.abort();
        }
    }
}

/// Process-local counters exposed at `/metrics`.
#[derive(Debug, Default)]
pub struct Metrics {
    pub http_requests: AtomicU64,
    pub executions: AtomicU64,
    pub steps: AtomicU64,
    pub leases: AtomicU64,
}

struct RateWindow {
    started: Instant,
    count: u64,
}

impl Default for RateWindow {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            count: 0,
        }
    }
}

/// Shared server state.
#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<Engine<ServerStore>>,
    pub config: ServerConfig,
    pub metrics: Arc<Metrics>,
    pub payload: Arc<PayloadCodec>,
    pub ready_notify: Arc<Notify>,
    rate: Arc<StdMutex<RateWindow>>,
    _background: Arc<BackgroundTasks>,
}

impl AppState {
    pub fn new(engine: Engine<ServerStore>, config: ServerConfig) -> Result<Self, EngineError> {
        let payload = match config.tenant_keys.as_deref() {
            Some(spec) if !spec.trim().is_empty() => PayloadCodec::with_keyring(
                spec,
                config.tenant_active_key_id.as_deref(),
                &config.redact_patterns,
            )?,
            _ => PayloadCodec::new(config.tenant_key.as_deref(), &config.redact_patterns)?,
        };
        let engine = Arc::new(engine);
        let ready_notify = Arc::new(Notify::new());
        let mut tasks = Vec::new();
        if tokio::runtime::Handle::try_current().is_ok() {
            if let Some(handle) = engine
                .store()
                .spawn_ready_listener(Arc::clone(&ready_notify))
            {
                tasks.push(handle);
            }
            if config.tick_interval_ms > 0 {
                let tick_engine = Arc::clone(&engine);
                let tick_notify = Arc::clone(&ready_notify);
                let interval = Duration::from_millis(config.tick_interval_ms);
                tasks.push(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(interval).await;
                        match tick_engine
                            .store()
                            .try_with_advisory_lock(TICK_LOCK_KEY, || tick_engine.tick())
                            .await
                        {
                            Ok(Some(events)) => {
                                if events_become_ready(&events) {
                                    tick_notify.notify_waiters();
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                tracing::warn!(%error, "background tick failed");
                            }
                        }
                    }
                }));
            }
            if config.purge_retention_days > 0 {
                let purge_engine = Arc::clone(&engine);
                let retention_ms = config.purge_retention_days.saturating_mul(86_400_000);
                tasks.push(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                        let now_ms = SystemClock.now().as_millis();
                        let before = Timestamp::from_millis(now_ms.saturating_sub(retention_ms));
                        match purge_engine
                            .store()
                            .try_with_advisory_lock(PURGE_LOCK_KEY, || {
                                purge_engine.store().purge_terminal_before(before)
                            })
                            .await
                        {
                            Ok(Some(purged)) if purged > 0 => {
                                tracing::info!(purged, "purged expired terminal executions");
                            }
                            Ok(_) => {}
                            Err(error) => {
                                tracing::warn!(%error, "background retention purge failed");
                            }
                        }
                    }
                }));
            }
        }
        Ok(Self {
            engine,
            config,
            metrics: Arc::new(Metrics::default()),
            payload: Arc::new(payload),
            ready_notify,
            rate: Arc::new(StdMutex::new(RateWindow::default())),
            _background: Arc::new(BackgroundTasks(tasks)),
        })
    }
}

fn events_become_ready(events: &[ExecutionEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ExecutionEvent::Ready { .. } | ExecutionEvent::WaitResolved { .. }
        )
    })
}

fn notify_if_ready(state: &AppState, execution: &Execution) {
    if execution.status == ExecutionStatus::Ready && !execution.paused {
        state.ready_notify.notify_waiters();
    }
}

/// Build the router.
pub fn app(state: AppState) -> Router {
    let metrics_state = state.clone();
    Router::new()
        .route("/health", get(health))
        .route("/v1/protocol", get(protocol_info))
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/openapi.json", get(openapi))
        .route("/", get(ui))
        .route("/ui", get(ui))
        .route("/ui/app.js", get(ui_app))
        .route("/ui/styles.css", get(ui_css))
        .route("/v1/executions", post(submit).get(list_executions))
        .route(
            "/v1/executions/:id",
            get(get_execution).delete(purge_execution),
        )
        .route("/v1/executions/:id/steps/:key", get(get_step))
        .route("/v1/executions/:id/cancel", post(cancel))
        .route("/v1/executions/:id/pause", post(pause))
        .route("/v1/executions/:id/resume", post(resume))
        .route("/v1/executions/:id/retry", post(retry_execution))
        .route("/v1/executions/:id/signals", post(signal))
        .route("/v1/executions/:id/events", get(events))
        .route(
            "/v1/executions/:id/children",
            post(submit_child).get(children),
        )
        .route(
            "/v1/executions/:id/children/reserved",
            post(submit_child_reserved),
        )
        .route("/v1/executions/:id/budget", post(set_budget))
        .route("/v1/executions/:id/state", get(get_state))
        .route(
            "/v1/executions/:id/waits/:wait_id/resolve",
            post(resolve_wait),
        )
        .route("/v1/executions/:id/reassign", post(reassign_version))
        .route(
            "/v1/workloads/:name/versions/:version/contract",
            post(register_contract).get(get_contract),
        )
        .route("/v1/workloads/:name/impact", get(impact))
        .route(
            "/v1/worker/run-sessions/lease",
            post(worker_run_session_lease),
        )
        .route(
            "/v1/worker/run-sessions/:id/heartbeat",
            post(worker_run_session_heartbeat),
        )
        .route(
            "/v1/worker/run-sessions/:id/steps",
            post(worker_run_session_commit),
        )
        .route(
            "/v1/worker/run-sessions/:id/steps/batch",
            post(worker_run_session_commit_batch),
        )
        .route("/v1/worker/register", post(worker_register))
        .route(
            "/v1/worker/run-sessions/:id/complete",
            post(worker_run_session_complete),
        )
        .route(
            "/v1/worker/run-sessions/:id/fail",
            post(worker_run_session_fail),
        )
        .route(
            "/v1/worker/run-sessions/:id/suspend",
            post(worker_run_session_suspend),
        )
        .route("/v1/worker/lease", post(worker_lease))
        .route("/v1/worker/heartbeat", post(worker_heartbeat))
        .route("/v1/worker/steps", post(worker_commit))
        .route("/v1/worker/complete", post(worker_complete))
        .route("/v1/worker/fail", post(worker_fail))
        .route("/v1/worker/suspend", post(worker_suspend))
        .route("/v1/worker/state", post(worker_set_state))
        .route("/v1/worker/state/delete", post(worker_delete_state))
        .route("/v1/worker/usage", post(worker_charge))
        .route("/v1/admin/tick", post(admin_tick))
        .route("/v1/admin/purge", post(admin_purge))
        .layer(middleware::from_fn(request_id))
        .layer(middleware::from_fn_with_state(
            metrics_state,
            metrics_middleware,
        ))
        .layer(ConcurrencyLimitLayer::new(64))
        .layer(DefaultBodyLimit::max(1_048_576))
        .with_state(state)
}

/// Run the HTTP server until shutdown.
pub async fn serve(listener: TcpListener, state: AppState) -> std::io::Result<()> {
    axum::serve(listener, app(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
}

/// Bind `addr` and serve.
pub async fn serve_addr(addr: &str, state: AppState) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr).await?;
    serve(listener, state).await
}

/// Wait for Ctrl-C.
pub async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn health() -> StatusCode {
    StatusCode::OK
}

/// Protocol advertisement for worker/client negotiation. Unauthenticated,
/// like `/health`, so clients can probe before they have credentials wired.
async fn protocol_info() -> Json<ProtocolInfo> {
    Json(ProtocolInfo::current())
}

async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    let body = format!(
        "# HELP engine_http_requests_total HTTP requests handled\n\
         # TYPE engine_http_requests_total counter\n\
         engine_http_requests_total {}\n\
         # HELP engine_executions_total Executions submitted\n\
         # TYPE engine_executions_total counter\n\
         engine_executions_total {}\n\
         # HELP engine_steps_total Steps committed\n\
         # TYPE engine_steps_total counter\n\
         engine_steps_total {}\n\
         # HELP engine_leases_total Worker leases granted\n\
         # TYPE engine_leases_total counter\n\
         engine_leases_total {}\n",
        state.metrics.http_requests.load(Ordering::Relaxed),
        state.metrics.executions.load(Ordering::Relaxed),
        state.metrics.steps.load(Ordering::Relaxed),
        state.metrics.leases.load(Ordering::Relaxed),
    );
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], body)
}

async fn ready(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    let engine = &state.engine;
    engine
        .ping()
        .await
        .map(|()| StatusCode::OK)
        .map_err(ApiError::from)
}

async fn openapi() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json")],
        include_str!("../openapi.json"),
    )
}

async fn ui() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("../ui/index.html"),
    )
}

async fn ui_app() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("../ui/app.js"),
    )
}

async fn ui_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../ui/styles.css"),
    )
}

fn reveal_execution(state: &AppState, mut execution: Execution) -> Result<Execution, ApiError> {
    state.payload.reveal_execution(&mut execution)?;
    Ok(execution)
}

fn reveal_executions(
    state: &AppState,
    executions: Vec<Execution>,
) -> Result<Vec<Execution>, ApiError> {
    executions
        .into_iter()
        .map(|execution| reveal_execution(state, execution))
        .collect()
}

fn reveal_suspend(
    state: &AppState,
    mut outcome: SuspendOutcome,
) -> Result<SuspendOutcome, ApiError> {
    match &mut outcome {
        SuspendOutcome::Waiting(wait) => state.payload.reveal_wait(wait)?,
        SuspendOutcome::Resolved { wait, .. } => state.payload.reveal_wait(wait)?,
    }
    Ok(outcome)
}

async fn submit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(command): Json<SubmitExecution>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let mut command = command;
    command.input = state.payload.redact(command.input);
    state.metrics.executions.fetch_add(1, Ordering::Relaxed);
    let engine = &state.engine;
    let execution = engine.submit(command).await?;
    notify_if_ready(&state, &execution);
    Ok(Json(reveal_execution(&state, execution)?))
}

async fn list_executions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Execution>>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(reveal_executions(&state, engine.list().await?)?))
}

async fn get_execution(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine.get(&ExecutionId::from(id.as_str())).await?,
    )?))
}

async fn get_step(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, key)): Path<(String, String)>,
) -> Result<Json<Option<kasitek_execution_contracts::StepRecord>>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let mut step = engine
        .get_step(&ExecutionId::from(id.as_str()), &StepKey::from(key))
        .await?;
    if let Some(record) = &mut step {
        record.output = state.payload.reveal(record.output.clone())?;
        record.input = state.payload.reveal(record.input.clone())?;
    }
    Ok(Json(step))
}

async fn cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<CancelRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(
        engine
            .cancel(&ExecutionId::from(id.as_str()), request.reason)
            .await?,
    ))
}

async fn pause(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine.pause(&ExecutionId::from(id.as_str())).await?,
    )?))
}

async fn resume(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let execution = engine.resume(&ExecutionId::from(id.as_str())).await?;
    notify_if_ready(&state, &execution);
    Ok(Json(reveal_execution(&state, execution)?))
}

async fn retry_execution(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let execution = engine.retry(&ExecutionId::from(id.as_str())).await?;
    notify_if_ready(&state, &execution);
    Ok(Json(reveal_execution(&state, execution)?))
}

async fn purge_execution(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    engine.purge(&ExecutionId::from(id.as_str())).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn signal(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<SignalRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let execution = engine
        .signal(
            &ExecutionId::from(id.as_str()),
            request.name,
            request.payload,
        )
        .await?;
    notify_if_ready(&state, &execution);
    Ok(Json(execution))
}

async fn events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<EventsQuery>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    authorize(&state, &headers)?;
    let events = {
        let engine = &state.engine;
        engine
            .store()
            .events(&ExecutionId::from(id.as_str()))
            .await?
    };
    let after = query.after.unwrap_or(0);
    let stream = stream::iter(
        events
            .into_iter()
            .enumerate()
            .skip(after)
            .map(|(index, event)| {
                let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_owned());
                Ok(Event::default()
                    .id((index + 1).to_string())
                    .event("execution")
                    .data(data))
            }),
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn resolve_wait(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, wait_id)): Path<(String, String)>,
    Json(resolution): Json<WaitResolution>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let execution = engine
        .resolve_wait(
            &ExecutionId::from(id.as_str()),
            &WaitId::from(wait_id.as_str()),
            resolution,
        )
        .await?;
    notify_if_ready(&state, &execution);
    Ok(Json(execution))
}

async fn reassign_version(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<ReassignRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine
            .reassign_version(&ExecutionId::from(id.as_str()), request.version)
            .await?,
    )?))
}

async fn register_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((name, version)): Path<(String, String)>,
    Json(request): Json<ContractRequest>,
) -> Result<Json<WorkloadContract>, ApiError> {
    authorize(&state, &headers)?;
    let contract = WorkloadContract {
        workload: name,
        version,
        compatible_with: request.compatible_with,
        steps: request.steps,
        dynamic_keys: request.dynamic_keys,
        allowed_kinds: request.allowed_kinds,
    };
    let engine = &state.engine;
    engine.register_contract(contract.clone()).await?;
    Ok(Json(contract))
}

async fn get_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((name, version)): Path<(String, String)>,
) -> Result<Json<Option<WorkloadContract>>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(engine.get_contract(&name, &version).await?))
}

async fn impact(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Query(query): Query<ImpactQuery>,
) -> Result<Json<DeployImpact>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(
        engine.deploy_impact(&name, &query.from, &query.to).await?,
    ))
}

async fn submit_child(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(command): Json<SubmitExecution>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let mut command = command;
    command.input = state.payload.redact(command.input);
    state.metrics.executions.fetch_add(1, Ordering::Relaxed);
    let engine = &state.engine;
    let execution = engine
        .submit_child(&ExecutionId::from(id.as_str()), command)
        .await?;
    notify_if_ready(&state, &execution);
    Ok(Json(reveal_execution(&state, execution)?))
}

async fn submit_child_reserved(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<ReservedChildRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let mut command = request.command;
    command.input = state.payload.redact(command.input);
    state.metrics.executions.fetch_add(1, Ordering::Relaxed);
    let engine = &state.engine;
    let execution = engine
        .submit_child_with_budget(&ExecutionId::from(id.as_str()), command, request.budget)
        .await?;
    notify_if_ready(&state, &execution);
    Ok(Json(reveal_execution(&state, execution)?))
}

async fn children(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<Execution>>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(reveal_executions(
        &state,
        engine.children(&ExecutionId::from(id.as_str())).await?,
    )?))
}

async fn set_budget(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(budget): Json<Budget>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine
            .set_budget(&ExecutionId::from(id.as_str()), budget)
            .await?,
    )?))
}

async fn get_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<std::collections::BTreeMap<String, JsonValue>>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let mut state_map = engine.state(&ExecutionId::from(id.as_str())).await?;
    for value in state_map.values_mut() {
        *value = state.payload.reveal(value.clone())?;
    }
    Ok(Json(state_map))
}

async fn worker_set_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<StateRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/state")?;
    let engine = &state.engine;
    let value = state.payload.protect(request.value)?;
    Ok(Json(reveal_execution(
        &state,
        engine.set_state(&request.lease, request.key, value).await?,
    )?))
}

async fn worker_delete_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<StateDeleteRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/state/delete")?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine.delete_state(&request.lease, &request.key).await?,
    )?))
}

async fn worker_charge(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<UsageRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/usage")?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine
            .charge(&request.lease, request.tokens, request.cost_micros)
            .await?,
    )?))
}

async fn worker_lease(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LeaseRequest>,
) -> Result<Json<Option<Lease>>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/lease")?;
    let engine = &state.engine;
    let lease = engine.lease(request.worker_id, request.lease_ms).await?;
    if lease.is_some() {
        state.metrics.leases.fetch_add(1, Ordering::Relaxed);
    }
    Ok(Json(lease))
}

async fn worker_heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<HeartbeatRequest>,
) -> Result<Json<Lease>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/heartbeat")?;
    let engine = &state.engine;
    Ok(Json(
        engine.heartbeat(&request.lease, request.lease_ms).await?,
    ))
}

async fn worker_run_session_lease(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LeaseRequest>,
) -> Result<Json<Option<Lease>>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/run-sessions/lease")?;
    let deadline = Instant::now() + Duration::from_millis(request.wait_ms.min(30_000));
    loop {
        // Register before checking for work so notifications fired during lease() are not lost.
        let notified = state.ready_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let lease = {
            let engine = &state.engine;
            engine
                .lease(request.worker_id.clone(), request.lease_ms)
                .await?
        };
        if lease.is_some() {
            state.metrics.leases.fetch_add(1, Ordering::Relaxed);
            return Ok(Json(lease));
        }
        let now = Instant::now();
        if request.wait_ms == 0 || now >= deadline {
            return Ok(Json(None));
        }
        let wait_for = (deadline - now).min(Duration::from_secs(5));
        tokio::select! {
            () = &mut notified => {}
            () = tokio::time::sleep(wait_for) => {}
        }
    }
}

fn ensure_run(lease: &Lease, id: &str) -> Result<(), ApiError> {
    if lease.execution_id.as_str() == id {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "lease execution does not match run session",
        ))
    }
}

async fn worker_run_session_heartbeat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<HeartbeatRequest>,
) -> Result<Json<Lease>, ApiError> {
    authorize(&state, &headers)?;
    ensure_run(&request.lease, &id)?;
    authorize_worker(
        &state,
        &headers,
        "POST",
        &format!("/v1/worker/run-sessions/{id}/heartbeat"),
    )?;
    let engine = &state.engine;
    Ok(Json(
        engine.heartbeat(&request.lease, request.lease_ms).await?,
    ))
}

async fn worker_run_session_commit(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<CommitStepRequest>,
) -> Result<Json<kasitek_execution_contracts::StepRecord>, ApiError> {
    authorize(&state, &headers)?;
    ensure_run(&request.lease, &id)?;
    authorize_worker(
        &state,
        &headers,
        "POST",
        &format!("/v1/worker/run-sessions/{id}/steps"),
    )?;
    state.metrics.steps.fetch_add(1, Ordering::Relaxed);
    let engine = &state.engine;
    let input = state.payload.protect(request.input)?;
    let output = state.payload.protect(request.output)?;
    let mut step = engine
        .commit_step(&request.lease, request.key, request.kind, input, output)
        .await?;
    step.input = state.payload.reveal(step.input)?;
    step.output = state.payload.reveal(step.output)?;
    Ok(Json(step))
}

async fn worker_run_session_commit_batch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<BatchCommitRequest>,
) -> Result<Json<Vec<kasitek_execution_contracts::StepRecord>>, ApiError> {
    authorize(&state, &headers)?;
    ensure_run(&request.lease, &id)?;
    authorize_worker(
        &state,
        &headers,
        "POST",
        &format!("/v1/worker/run-sessions/{id}/steps/batch"),
    )?;
    state
        .metrics
        .steps
        .fetch_add(request.steps.len() as u64, Ordering::Relaxed);
    let engine = &state.engine;
    let mut steps = Vec::with_capacity(request.steps.len());
    for step in request.steps {
        steps.push(StepInput {
            key: step.key,
            kind: step.kind,
            input: state.payload.protect(step.input)?,
            output: state.payload.protect(step.output)?,
        });
    }
    let mut records = engine.commit_steps(&request.lease, steps).await?;
    for record in &mut records {
        record.input = state.payload.reveal(record.input.clone())?;
        record.output = state.payload.reveal(record.output.clone())?;
    }
    Ok(Json(records))
}

async fn worker_register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RegisterRequest>,
) -> Result<Json<RegisterResponse>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/register")?;
    let negotiated = negotiate_protocol(request.protocol_version)?;
    Ok(Json(RegisterResponse {
        protocol_version: negotiated,
        worker_id: request.worker_id,
        capabilities: request.capabilities,
    }))
}

async fn worker_run_session_complete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<CompleteRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    ensure_run(&request.lease, &id)?;
    authorize_worker(
        &state,
        &headers,
        "POST",
        &format!("/v1/worker/run-sessions/{id}/complete"),
    )?;
    let engine = &state.engine;
    let output = state.payload.protect(request.output)?;
    Ok(Json(reveal_execution(
        &state,
        engine.complete(&request.lease, output).await?,
    )?))
}

async fn worker_run_session_fail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<FailRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    ensure_run(&request.lease, &id)?;
    authorize_worker(
        &state,
        &headers,
        "POST",
        &format!("/v1/worker/run-sessions/{id}/fail"),
    )?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine.fail(&request.lease, request.error).await?,
    )?))
}

async fn worker_run_session_suspend(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<SuspendRequest>,
) -> Result<Json<kasitek_execution_contracts::SuspendOutcome>, ApiError> {
    authorize(&state, &headers)?;
    ensure_run(&request.lease, &id)?;
    authorize_worker(
        &state,
        &headers,
        "POST",
        &format!("/v1/worker/run-sessions/{id}/suspend"),
    )?;
    let engine = &state.engine;
    let mut wait = request.wait;
    if let WaitKind::Approval { request, .. } = &mut wait {
        *request = state.payload.protect(request.clone())?;
    }
    let outcome = engine.suspend(&request.lease, request.op_id, wait).await?;
    Ok(Json(reveal_suspend(&state, outcome)?))
}

async fn worker_commit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CommitStepRequest>,
) -> Result<Json<kasitek_execution_contracts::StepRecord>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/steps")?;
    state.metrics.steps.fetch_add(1, Ordering::Relaxed);
    let engine = &state.engine;
    let input = state.payload.protect(request.input)?;
    let output = state.payload.protect(request.output)?;
    let mut step = engine
        .commit_step(&request.lease, request.key, request.kind, input, output)
        .await?;
    step.input = state.payload.reveal(step.input)?;
    step.output = state.payload.reveal(step.output)?;
    Ok(Json(step))
}

async fn worker_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CompleteRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/complete")?;
    let engine = &state.engine;
    let output = state.payload.protect(request.output)?;
    Ok(Json(reveal_execution(
        &state,
        engine.complete(&request.lease, output).await?,
    )?))
}

async fn worker_fail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<FailRequest>,
) -> Result<Json<Execution>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/fail")?;
    let engine = &state.engine;
    Ok(Json(reveal_execution(
        &state,
        engine.fail(&request.lease, request.error).await?,
    )?))
}

async fn worker_suspend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SuspendRequest>,
) -> Result<Json<kasitek_execution_contracts::SuspendOutcome>, ApiError> {
    authorize(&state, &headers)?;
    authorize_worker(&state, &headers, "POST", "/v1/worker/suspend")?;
    let engine = &state.engine;
    let mut wait = request.wait;
    if let WaitKind::Approval { request, .. } = &mut wait {
        *request = state.payload.protect(request.clone())?;
    }
    let outcome = engine.suspend(&request.lease, request.op_id, wait).await?;
    Ok(Json(reveal_suspend(&state, outcome)?))
}

async fn admin_tick(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ExecutionEvent>>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let events = engine.tick().await?;
    if events_become_ready(&events) {
        state.ready_notify.notify_waiters();
    }
    Ok(Json(events))
}

async fn admin_purge(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PurgeRequest>,
) -> Result<Json<PurgeResponse>, ApiError> {
    authorize(&state, &headers)?;
    let engine = &state.engine;
    let purged = engine
        .store()
        .purge_terminal_before(kasitek_execution_contracts::Timestamp::from_millis(
            request.before,
        ))
        .await?;
    Ok(Json(PurgeResponse { purged }))
}

fn authorize(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    if let Some(expected) = state.config.auth_token.as_deref() {
        let provided = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        if provided != Some(expected) {
            return Err(ApiError::unauthorized("invalid bearer token"));
        }
    }
    if !state.config.tenant_id.is_empty() {
        let provided = headers
            .get("x-tenant-id")
            .and_then(|value| value.to_str().ok());
        if provided != Some(state.config.tenant_id.as_str()) {
            return Err(ApiError::forbidden("tenant mismatch"));
        }
    }
    check_rate(state)?;
    Ok(())
}

fn check_rate(state: &AppState) -> Result<(), ApiError> {
    let mut window = state
        .rate
        .lock()
        .map_err(|_| ApiError::internal("rate limiter unavailable"))?;
    if window.started.elapsed() >= Duration::from_secs(60) {
        *window = RateWindow::default();
    }
    if state.config.rate_limit_per_minute > 0
        && window.count >= u64::from(state.config.rate_limit_per_minute)
    {
        return Err(ApiError::too_many_requests(
            "process request rate limit exceeded",
        ));
    }
    window.count += 1;
    Ok(())
}

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn authorize_worker(
    state: &AppState,
    headers: &HeaderMap,
    method: &str,
    path: &str,
) -> Result<(), ApiError> {
    let Some(secret) = state.config.worker_secret.as_deref() else {
        return Ok(());
    };
    let worker_id = headers
        .get("x-worker-id")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing x-worker-id"))?;
    let timestamp = headers
        .get("x-worker-timestamp")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| ApiError::unauthorized("missing x-worker-timestamp"))?;
    let signature = headers
        .get("x-worker-signature")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing x-worker-signature"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    let now = u64::try_from(now).unwrap_or(u64::MAX);
    if timestamp.abs_diff(now) > 300_000 {
        return Err(ApiError::unauthorized("worker signature expired"));
    }
    let canonical = format!("{timestamp}\n{method}\n{path}\n{worker_id}");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .map_err(|_| ApiError::internal("invalid worker secret"))?;
    mac.update(canonical.as_bytes());
    let expected = hex::encode(mac.finalize().into_bytes());
    if expected.as_bytes().ct_eq(signature.as_bytes()).unwrap_u8() != 1 {
        return Err(ApiError::unauthorized("invalid worker signature"));
    }
    Ok(())
}

async fn metrics_middleware(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    state.metrics.http_requests.fetch_add(1, Ordering::Relaxed);
    next.run(request).await
}

async fn request_id(request: axum::extract::Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("req-{}", REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed)));
    let mut response = next.run(request).await;
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert("x-request-id", value);
    }
    tracing::info!(
        method = %method,
        path = %path,
        status = response.status().as_u16(),
        request_id = %request_id,
        "http_request"
    );
    response
}

/// JSON error envelope.
#[derive(Debug, Serialize)]
pub struct ApiErrorBody {
    pub error: ApiErrorDetail,
}

/// Error detail.
#[derive(Debug, Serialize)]
pub struct ApiErrorDetail {
    pub code: String,
    pub message: String,
}

/// HTTP API error.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    #[must_use]
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: message.into(),
        }
    }

    #[must_use]
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "FORBIDDEN",
            message: message.into(),
        }
    }

    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "INTERNAL",
            message: message.into(),
        }
    }

    #[must_use]
    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "RATE_LIMITED",
            message: message.into(),
        }
    }
}

impl From<EngineError> for ApiError {
    fn from(error: EngineError) -> Self {
        let (status, code) = match &error {
            EngineError::NotFound(_) => (StatusCode::NOT_FOUND, "NOT_FOUND"),
            EngineError::Validation(_) => (StatusCode::BAD_REQUEST, "VALIDATION"),
            EngineError::InvalidTransition(_) => (StatusCode::CONFLICT, "INVALID_TRANSITION"),
            EngineError::StaleAttempt => (StatusCode::CONFLICT, "STALE_ATTEMPT"),
            EngineError::LeaseExpired => (StatusCode::CONFLICT, "LEASE_EXPIRED"),
            EngineError::IdempotencyConflict => (StatusCode::CONFLICT, "IDEMPOTENCY_CONFLICT"),
            EngineError::Terminal => (StatusCode::CONFLICT, "TERMINAL"),
            EngineError::Conflict(_) => (StatusCode::CONFLICT, "CONFLICT"),
            EngineError::Store(_) => (StatusCode::INTERNAL_SERVER_ERROR, "STORE"),
            EngineError::ProtocolMismatch(_) => (StatusCode::UPGRADE_REQUIRED, "PROTOCOL_MISMATCH"),
            EngineError::UnsupportedSchemaVersion(_) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "UNSUPPORTED_SCHEMA_VERSION",
            ),
        };
        Self {
            status,
            code,
            message: error.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: ApiErrorDetail {
                    code: self.code.to_owned(),
                    message: self.message,
                },
            }),
        )
            .into_response()
    }
}

#[derive(Debug, Deserialize)]
struct CancelRequest {
    reason: String,
}

#[derive(Debug, Deserialize)]
struct SignalRequest {
    name: String,
    payload: JsonValue,
}

#[derive(Debug, Deserialize)]
struct LeaseRequest {
    worker_id: WorkerId,
    lease_ms: u64,
    #[serde(default)]
    wait_ms: u64,
}

#[derive(Debug, Deserialize)]
struct HeartbeatRequest {
    lease: Lease,
    lease_ms: u64,
}

#[derive(Debug, Deserialize)]
struct CommitStepRequest {
    lease: Lease,
    key: StepKey,
    kind: StepKind,
    input: JsonValue,
    output: JsonValue,
}

#[derive(Debug, Deserialize)]
struct BatchCommitRequest {
    lease: Lease,
    steps: Vec<BatchStep>,
}

#[derive(Debug, Deserialize)]
struct BatchStep {
    key: StepKey,
    kind: StepKind,
    input: JsonValue,
    output: JsonValue,
}

#[derive(Debug, Deserialize)]
struct RegisterRequest {
    worker_id: WorkerId,
    #[serde(default)]
    capabilities: Vec<String>,
    /// Optional: protocol version the worker wants to negotiate.
    #[serde(default)]
    protocol_version: Option<u32>,
}

#[derive(Debug, Serialize)]
struct RegisterResponse {
    protocol_version: u32,
    worker_id: WorkerId,
    capabilities: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CompleteRequest {
    lease: Lease,
    output: JsonValue,
}

#[derive(Debug, Deserialize)]
struct FailRequest {
    lease: Lease,
    error: ExecutionError,
}

#[derive(Debug, Deserialize)]
struct SuspendRequest {
    lease: Lease,
    op_id: StepKey,
    wait: WaitKind,
}

#[derive(Debug, Deserialize)]
struct ReassignRequest {
    version: String,
}

#[derive(Debug, Deserialize)]
struct ContractRequest {
    #[serde(default)]
    compatible_with: Vec<String>,
    steps: Vec<StepContract>,
    #[serde(default)]
    dynamic_keys: bool,
    #[serde(default)]
    allowed_kinds: Vec<StepKind>,
}

#[derive(Debug, Deserialize)]
struct ImpactQuery {
    from: String,
    to: String,
}

#[derive(Debug, Deserialize)]
struct EventsQuery {
    after: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct StateRequest {
    lease: Lease,
    key: String,
    value: JsonValue,
}

#[derive(Debug, Deserialize)]
struct StateDeleteRequest {
    lease: Lease,
    key: String,
}

#[derive(Debug, Deserialize)]
struct UsageRequest {
    lease: Lease,
    tokens: u64,
    cost_micros: u64,
}

#[derive(Debug, Deserialize)]
struct ReservedChildRequest {
    command: SubmitExecution,
    budget: Budget,
}

#[derive(Debug, Deserialize)]
struct PurgeRequest {
    before: u64,
}

#[derive(Debug, Serialize)]
struct PurgeResponse {
    purged: u64,
}

/// Build a rustls configuration that requires client certificates chaining
/// to `client_ca_pem` (mTLS). The handshake fails for clients without a
/// certificate or with one issued by a different CA.
///
/// Certificate identity (subject/SAN) is available to handlers via the
/// TLS connection; authorization still applies the normal bearer-token,
/// tenant, and worker-signature checks on top.
pub fn mtls_rustls_config(
    cert_pem: &[u8],
    key_pem: &[u8],
    client_ca_pem: &[u8],
) -> Result<axum_server::tls_rustls::RustlsConfig, std::io::Error> {
    use rustls_pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};

    fn io_err(message: impl Into<String>) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, message.into())
    }

    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| io_err(format!("invalid server certificate PEM: {e}")))?;
    if certs.is_empty() {
        return Err(io_err("server certificate PEM contains no certificates"));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem)
        .map_err(|e| io_err(format!("invalid private key PEM: {e}")))?;

    let mut roots = rustls::RootCertStore::empty();
    let ca_certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(client_ca_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| io_err(format!("invalid client CA PEM: {e}")))?;
    if ca_certs.is_empty() {
        return Err(io_err("client CA PEM contains no certificates"));
    }
    let (added, _) = roots.add_parsable_certificates(ca_certs);
    if added == 0 {
        return Err(io_err("client CA PEM contains no usable certificates"));
    }

    let provider = match rustls::crypto::CryptoProvider::get_default() {
        Some(provider) => provider.clone(),
        None => {
            let provider = rustls::crypto::aws_lc_rs::default_provider();
            let _ = provider.clone().install_default();
            std::sync::Arc::new(provider)
        }
    };

    let verifier = rustls::server::WebPkiClientVerifier::builder(roots.into())
        .build()
        .map_err(|e| io_err(format!("invalid client CA store: {e}")))?;

    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
        .map_err(|e| io_err(format!("unsupported TLS versions: {e}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .map_err(|e| io_err(format!("invalid server certificate/key: {e}")))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];

    Ok(axum_server::tls_rustls::RustlsConfig::from_config(
        std::sync::Arc::new(config),
    ))
}
