//! Engine errors.

use thiserror::Error;

/// Errors returned by the engine and its stores.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EngineError {
    #[error("execution not found: {0}")]
    NotFound(String),
    #[error("invalid transition: {0}")]
    InvalidTransition(String),
    #[error("stale attempt")]
    StaleAttempt,
    #[error("lease expired")]
    LeaseExpired,
    #[error("idempotency conflict")]
    IdempotencyConflict,
    #[error("execution is already terminal")]
    Terminal,
    #[error("validation: {0}")]
    Validation(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("store error: {0}")]
    Store(String),
    #[error("protocol mismatch: {0}")]
    ProtocolMismatch(String),
    #[error("unsupported execution schema version: {0}")]
    UnsupportedSchemaVersion(u32),
}
