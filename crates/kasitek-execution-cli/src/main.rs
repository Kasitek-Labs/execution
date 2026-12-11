//! Command-line client for the execution engine.
//!
//! Exit-code contract:
//! - `0` — success; the result is printed as JSON on stdout.
//! - `1` — engine/store failure; a JSON error object
//!   `{"error":{"code":..., "message":...}}` is printed on stderr.
//! - `2` — usage error (clap parse failures and invalid argument values
//!   such as malformed `--input` JSON); JSON error on stderr for
//!   value-level usage errors.
//!
//! stdout is reserved for machine-readable output; diagnostics go to stderr.

use clap::{Args, Parser, Subcommand};
use kasitek_execution_contracts::{
    AttemptId, EngineError, ExecutionError, ExecutionId, JsonValue, Lease, RetryPolicy, StepKey,
    StepKind, SubmitExecution, Timestamp, WorkerId, WorkloadRef,
};
use kasitek_execution_core::{Engine, SystemClock};
use kasitek_execution_store_sqlite::SqliteStore;
use std::fmt;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(name = "kasitek-execution", about = "Durable execution engine CLI")]
struct Cli {
    /// SQLite database path.
    #[arg(long, default_value = "engine.sqlite")]
    db: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Accept a new execution.
    Submit(SubmitArgs),
    /// Lease the next ready execution.
    Lease(LeaseCliArgs),
    /// Extend a lease.
    Heartbeat(HeartbeatArgs),
    /// Commit a durable step.
    Commit(CommitArgs),
    /// Complete a leased execution.
    Complete(CompleteArgs),
    /// Fail a leased execution.
    Fail(FailArgs),
    /// Print one execution.
    Status { id: String },
    /// Print one execution's persisted events.
    Events { id: String },
    /// List executions.
    List,
    /// Deliver a signal.
    Signal {
        id: String,
        name: String,
        payload: String,
    },
    /// Cancel an execution.
    Cancel { id: String, reason: String },
    /// Pause leasing.
    Pause { id: String },
    /// Resume a paused execution.
    Resume { id: String },
    /// Advance timers, retries, and expired leases.
    Tick,
    /// Purge terminal executions updated before a Unix-millisecond timestamp.
    Purge { before: u64 },
}

#[derive(Debug, Args)]
struct SubmitArgs {
    #[arg(long)]
    id: String,
    #[arg(long)]
    workload: String,
    #[arg(long, default_value = "v1")]
    version: String,
    #[arg(long)]
    input: String,
    #[arg(long)]
    idempotency_key: Option<String>,
    #[arg(long)]
    max_attempts: Option<u32>,
}

#[derive(Debug, Args)]
struct LeaseCliArgs {
    #[arg(long, default_value = "cli-worker")]
    worker: String,
    #[arg(long, default_value_t = 30_000)]
    lease_ms: u64,
}

#[derive(Debug, Args, Clone)]
struct LeaseArgs {
    #[arg(long)]
    execution: String,
    #[arg(long)]
    attempt: String,
    #[arg(long, default_value = "cli-worker")]
    worker: String,
    #[arg(long)]
    fencing: u64,
    #[arg(long, default_value_t = 0)]
    expires_at: u64,
}

impl LeaseArgs {
    fn to_lease(&self) -> Lease {
        Lease {
            execution_id: ExecutionId::from(self.execution.as_str()),
            attempt_id: AttemptId::from(self.attempt.as_str()),
            worker_id: WorkerId::from(self.worker.as_str()),
            fencing_token: self.fencing,
            expires_at: Timestamp::from_millis(self.expires_at),
        }
    }
}

#[derive(Debug, Args)]
struct HeartbeatArgs {
    #[command(flatten)]
    lease: LeaseArgs,
    #[arg(long, default_value_t = 30_000)]
    lease_ms: u64,
}

#[derive(Debug, Args)]
struct CommitArgs {
    #[command(flatten)]
    lease: LeaseArgs,
    #[arg(long)]
    step: String,
    #[arg(long, default_value = "task")]
    kind: String,
    #[arg(long, default_value = "{}")]
    input: String,
    #[arg(long)]
    output: String,
}

#[derive(Debug, Args)]
struct CompleteArgs {
    #[command(flatten)]
    lease: LeaseArgs,
    #[arg(long)]
    output: String,
}

#[derive(Debug, Args)]
struct FailArgs {
    #[command(flatten)]
    lease: LeaseArgs,
    #[arg(long)]
    code: String,
    #[arg(long)]
    message: String,
    #[arg(long)]
    retryable: bool,
}

/// CLI errors mapped to the documented exit-code contract.
enum CliError {
    /// Invalid argument value (exit 2).
    Usage(String),
    /// Engine/store failure (exit 1).
    Engine(EngineError),
    /// Anything else (exit 1).
    Other(String),
}

impl CliError {
    fn code(&self) -> &'static str {
        match self {
            CliError::Usage(_) => "USAGE",
            CliError::Engine(error) => match error {
                EngineError::NotFound(_) => "NOT_FOUND",
                EngineError::Validation(_) => "VALIDATION",
                EngineError::InvalidTransition(_) => "INVALID_TRANSITION",
                EngineError::StaleAttempt => "STALE_ATTEMPT",
                EngineError::LeaseExpired => "LEASE_EXPIRED",
                EngineError::IdempotencyConflict => "IDEMPOTENCY_CONFLICT",
                EngineError::Terminal => "TERMINAL",
                EngineError::Conflict(_) => "CONFLICT",
                EngineError::Store(_) => "STORE",
                EngineError::UnsupportedSchemaVersion(_) => "UNSUPPORTED_SCHEMA_VERSION",
                EngineError::ProtocolMismatch(_) => "PROTOCOL_MISMATCH",
            },
            CliError::Other(_) => "ERROR",
        }
    }

    fn exit_code(&self) -> ExitCode {
        match self {
            CliError::Usage(_) => ExitCode::from(2),
            CliError::Engine(_) | CliError::Other(_) => ExitCode::from(1),
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliError::Usage(message) => write!(f, "{message}"),
            CliError::Engine(error) => write!(f, "{error}"),
            CliError::Other(message) => write!(f, "{message}"),
        }
    }
}

impl From<EngineError> for CliError {
    fn from(error: EngineError) -> Self {
        CliError::Engine(error)
    }
}

impl From<serde_json::Error> for CliError {
    fn from(error: serde_json::Error) -> Self {
        CliError::Other(error.to_string())
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(value) => match serde_json::to_string_pretty(&value) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!(
                    "{}",
                    serde_json::json!({"error": {"code": "ERROR", "message": error.to_string()}})
                );
                ExitCode::from(1)
            }
        },
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::json!({
                    "error": { "code": error.code(), "message": error.to_string() }
                })
            );
            error.exit_code()
        }
    }
}

async fn run() -> Result<JsonValue, CliError> {
    let cli = Cli::parse();
    let store = SqliteStore::open(&cli.db).map_err(|e| CliError::Other(e.to_string()))?;
    let engine = Engine::new(store, Box::new(SystemClock));

    let value: JsonValue = match cli.command {
        Command::Submit(args) => {
            let execution = engine
                .submit(SubmitExecution {
                    execution_id: ExecutionId::from(args.id.as_str()),
                    workload: WorkloadRef::new(args.workload, args.version)?,
                    input: json_arg(&args.input)?,
                    idempotency_key: args.idempotency_key,
                    retry_policy: RetryPolicy {
                        max_attempts: args.max_attempts,
                        ..RetryPolicy::default()
                    },
                    budget: kasitek_execution_contracts::Budget::default(),
                })
                .await?;
            serde_json::to_value(execution)?
        }
        Command::Lease(args) => {
            let lease = engine
                .lease(WorkerId::from(args.worker), args.lease_ms)
                .await?;
            serde_json::to_value(lease)?
        }
        Command::Heartbeat(args) => {
            let lease = engine
                .heartbeat(&args.lease.to_lease(), args.lease_ms)
                .await?;
            serde_json::to_value(lease)?
        }
        Command::Commit(args) => {
            let record = engine
                .commit_step(
                    &args.lease.to_lease(),
                    StepKey::from(args.step),
                    StepKind::from(args.kind),
                    json_arg(&args.input)?,
                    json_arg(&args.output)?,
                )
                .await?;
            serde_json::to_value(record)?
        }
        Command::Complete(args) => {
            let execution = engine
                .complete(&args.lease.to_lease(), json_arg(&args.output)?)
                .await?;
            serde_json::to_value(execution)?
        }
        Command::Fail(args) => {
            let error = if args.retryable {
                ExecutionError::retryable(args.code, args.message)
            } else {
                ExecutionError::terminal(args.code, args.message)
            };
            let execution = engine.fail(&args.lease.to_lease(), error).await?;
            serde_json::to_value(execution)?
        }
        Command::Status { id } => {
            let execution = engine.get(&ExecutionId::from(id.as_str())).await?;
            serde_json::to_value(execution)?
        }
        Command::Events { id } => {
            let events = engine.store().events(&ExecutionId::from(id.as_str()))?;
            serde_json::to_value(events)?
        }
        Command::List => serde_json::to_value(engine.list().await?)?,
        Command::Signal { id, name, payload } => {
            let execution = engine
                .signal(&ExecutionId::from(id.as_str()), name, json_arg(&payload)?)
                .await?;
            serde_json::to_value(execution)?
        }
        Command::Cancel { id, reason } => {
            let execution = engine
                .cancel(&ExecutionId::from(id.as_str()), reason)
                .await?;
            serde_json::to_value(execution)?
        }
        Command::Pause { id } => {
            let execution = engine.pause(&ExecutionId::from(id.as_str())).await?;
            serde_json::to_value(execution)?
        }
        Command::Resume { id } => {
            let execution = engine.resume(&ExecutionId::from(id.as_str())).await?;
            serde_json::to_value(execution)?
        }
        Command::Tick => {
            let events = engine.tick().await?;
            serde_json::to_value(events)?
        }
        Command::Purge { before } => {
            let count = engine
                .store()
                .purge_terminal_before(Timestamp::from_millis(before))?;
            serde_json::json!({ "purged": count })
        }
    };

    Ok(value)
}

fn json_arg(value: &str) -> Result<JsonValue, CliError> {
    let content = match value.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path).map_err(|e| CliError::Usage(e.to_string()))?,
        None => value.to_owned(),
    };
    serde_json::from_str(&content).map_err(|e| CliError::Usage(e.to_string()))
}
