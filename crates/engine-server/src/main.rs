//! Server binary. Configure with environment variables:
//!
//! - `ENGINE_ADDR` (default `127.0.0.1:8080`)
//! - `ENGINE_DB` (SQLite, default `engine.sqlite`)
//! - `DATABASE_URL` (PostgreSQL; takes precedence over `ENGINE_DB`)
//! - `ENGINE_AUTH_TOKEN` (optional; enables bearer auth)
//! - `ENGINE_TENANT_ID` (default `default`; required as `x-tenant-id`)

use engine_core::{Engine, SystemClock};
use engine_server::{serve_addr, AppState, ServerConfig, ServerStore};
use engine_store_postgres::PgStore;
use engine_store_sqlite::SqliteStore;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .json()
        .try_init();

    let addr = std::env::var("ENGINE_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_owned());
    let db = std::env::var("ENGINE_DB").unwrap_or_else(|_| "engine.sqlite".to_owned());
    let auth_token = std::env::var("ENGINE_AUTH_TOKEN").ok();
    let tenant_id = std::env::var("ENGINE_TENANT_ID").unwrap_or_else(|_| "default".to_owned());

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
        },
    );
    eprintln!("kasitek-engine-server listening on {addr}");
    serve_addr(&addr, state).await?;
    Ok(())
}
