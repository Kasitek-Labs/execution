//! Server binary. Configure with environment variables:
//!
//! - `ENGINE_ADDR` (default `127.0.0.1:8080`)
//! - `ENGINE_DB` (SQLite, default `engine.sqlite`)
//! - `DATABASE_URL` (PostgreSQL; takes precedence over `ENGINE_DB`)
//! - `ENGINE_AUTH_TOKEN` (optional; enables bearer auth)
//! - `ENGINE_TENANT_ID` (default `default`; required as `x-tenant-id`)
//! - `ENGINE_WORKER_SECRET` (optional; enables signed worker requests)
//! - `ENGINE_TENANT_KEY` (optional; 32-byte hex key for journal encryption)
//! - `ENGINE_TENANT_KEYS` (optional; keyring `kid:hex,kid:hex` — takes
//!   precedence over `ENGINE_TENANT_KEY`; see docs/operations/security.md
//!   for the rotation procedure)
//! - `ENGINE_TENANT_ACTIVE_KEY_ID` (optional; required when the keyring
//!   has multiple keys)
//! - `ENGINE_REDACT_PATTERNS` (optional; comma-separated extra regexes)
//! - `ENGINE_RATE_LIMIT_PER_MINUTE` (default `600`; `0` disables the limit)
//! - `ENGINE_TICK_INTERVAL_MS` (default `2000`; `0` disables the built-in ticker)
//! - `ENGINE_PURGE_RETENTION_DAYS` (default `0`; `0` disables hourly terminal purge)
//! - `ENGINE_TLS_CERT` / `ENGINE_TLS_KEY` (optional; enable TLS)
//! - `ENGINE_TLS_CLIENT_CA` (optional; with cert/key, require client
//!   certificates chaining to this CA — mTLS)
//! - `OTEL_EXPORTER_OTLP_ENDPOINT` (optional; enable OTLP trace export)

use kasitek_execution_core::{Engine, SystemClock};
use kasitek_execution_server::{app, serve_addr, AppState, ServerConfig, ServerStore};
use kasitek_execution_store_postgres::PgStore;
use kasitek_execution_store_sqlite::SqliteStore;
use std::net::SocketAddr;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    kasitek_execution_server::telemetry::init_telemetry("kasitek-execution-server");

    let addr = std::env::var("ENGINE_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_owned());
    let db = std::env::var("ENGINE_DB").unwrap_or_else(|_| "engine.sqlite".to_owned());
    let auth_token = std::env::var("ENGINE_AUTH_TOKEN").ok();
    let tenant_id = std::env::var("ENGINE_TENANT_ID").unwrap_or_else(|_| "default".to_owned());
    let worker_secret = std::env::var("ENGINE_WORKER_SECRET").ok();
    let tenant_key = std::env::var("ENGINE_TENANT_KEY").ok();
    let tenant_keys = std::env::var("ENGINE_TENANT_KEYS").ok();
    let tenant_active_key_id = std::env::var("ENGINE_TENANT_ACTIVE_KEY_ID").ok();
    let rate_limit_per_minute = std::env::var("ENGINE_RATE_LIMIT_PER_MINUTE")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(600);
    let tick_interval_ms = std::env::var("ENGINE_TICK_INTERVAL_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(2_000);
    let purge_retention_days = std::env::var("ENGINE_PURGE_RETENTION_DAYS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let redact_patterns = std::env::var("ENGINE_REDACT_PATTERNS")
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|pattern| !pattern.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let store = match std::env::var("DATABASE_URL") {
        Ok(database_url) => {
            eprintln!("using PostgreSQL store");
            ServerStore::Postgres(PgStore::connect(&database_url).await?)
        }
        Err(_) => {
            eprintln!("using SQLite store at {db}");
            ServerStore::Sqlite(SqliteStore::open(db)?)
        }
    };
    let engine = Engine::new(store, Box::new(SystemClock));
    let state = AppState::new(
        engine,
        ServerConfig {
            auth_token,
            tenant_id,
            worker_secret,
            tenant_key,
            tenant_keys,
            tenant_active_key_id,
            redact_patterns,
            rate_limit_per_minute,
            tick_interval_ms,
            purge_retention_days,
        },
    )?;
    eprintln!("kasitek-execution-server listening on {addr}");

    let address: SocketAddr = addr.parse()?;
    let tls_cert = std::env::var("ENGINE_TLS_CERT").ok();
    let tls_key = std::env::var("ENGINE_TLS_KEY").ok();
    let tls_client_ca = std::env::var("ENGINE_TLS_CLIENT_CA").ok();
    match (&tls_cert, &tls_key, &tls_client_ca) {
        (Some(cert), Some(key), Some(client_ca)) => {
            let config = kasitek_execution_server::mtls_rustls_config(
                &std::fs::read(cert)?,
                &std::fs::read(key)?,
                &std::fs::read(client_ca)?,
            )?;
            eprintln!("kasitek-execution-server listening on {addr} (mTLS, client CA enforced)");
            axum_server::bind_rustls(address, config)
                .serve(app(state).into_make_service())
                .await?;
        }
        (Some(cert), Some(key), None) => {
            let config = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key).await?;
            axum_server::bind_rustls(address, config)
                .serve(app(state).into_make_service())
                .await?;
        }
        (_, _, Some(_)) => {
            return Err("ENGINE_TLS_CLIENT_CA requires ENGINE_TLS_CERT and ENGINE_TLS_KEY".into());
        }
        _ => serve_addr(&addr, state).await?,
    }
    Ok(())
}
