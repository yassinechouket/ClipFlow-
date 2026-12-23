//! Connections to ClipFlow's data stores: PostgreSQL (application data) and
//! Redis (publishing jobs, from a later milestone).
//!
//! Callers get one value, [`DataStores`], that is connected and verified at
//! startup, can report the health of every store, and runs every query.

mod postgres;
mod redis_client;
mod sessions;
mod users;
pub mod videos;

use std::time::Duration;

use serde::Serialize;
use sqlx::migrate::{MigrateError, Migrator};
use thiserror::Error;

use crate::config::Config;

/// How long connecting to a store may take at startup.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a health probe may take before the store counts as down.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The files in `backend/migrations`, embedded at compile time.
static MIGRATIONS: Migrator = sqlx::migrate!();

/// Live connections to every data store. Cheap to clone: clones share the pools.
#[derive(Clone)]
pub struct DataStores {
    postgres: sqlx::PgPool,
    redis: redis::aio::ConnectionManager,
}

#[derive(Debug, Error)]
pub enum ConnectError {
    #[error("could not connect to PostgreSQL: {0}")]
    Postgres(#[source] sqlx::Error),
    #[error("could not connect to Redis: {0}")]
    Redis(#[source] redis::RedisError),
    #[error("timed out connecting to {0}")]
    Timeout(&'static str),
}

/// Result of probing each store; serialized into the `/health` response.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct StoresHealth {
    pub postgres: Status,
    pub redis: Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Up,
    Down,
}

impl StoresHealth {
    pub fn all_up(&self) -> bool {
        self.postgres == Status::Up && self.redis == Status::Up
    }
}

impl DataStores {
    /// Connects to every store and proves each connection works, so the API
    /// never starts half-connected.
    pub async fn connect(config: &Config) -> Result<Self, ConnectError> {
        let postgres = postgres::connect(&config.database_url).await?;
        tracing::info!("connected to PostgreSQL");
        let redis = redis_client::connect(&config.redis_url).await?;
        tracing::info!("connected to Redis");
        Ok(Self { postgres, redis })
    }

    /// Brings the database schema up to date. Safe to run from several processes at once:
    /// SQLx takes a database lock.
    pub async fn migrate(&self) -> Result<(), MigrateError> {
        MIGRATIONS.run(&self.postgres).await?;
        tracing::info!("database schema is up to date");
        Ok(())
    }

    /// Stores for tests of code that uses only PostgreSQL: nothing listens at the Redis
    /// address.
    #[cfg(test)]
    pub fn with_postgres_only(postgres: sqlx::PgPool) -> Self {
        let client = redis::Client::open("redis://127.0.0.1:1").unwrap();
        let config = redis::aio::ConnectionManagerConfig::new();
        let redis = redis::aio::ConnectionManager::new_lazy_with_config(client, config).unwrap();
        Self { postgres, redis }
    }

    /// Probes every store concurrently. Never fails: a store that errors or
    /// exceeds the probe timeout is reported as down and the cause is logged.
    pub async fn health(&self) -> StoresHealth {
        let (postgres, redis) = tokio::join!(
            probe("postgres", postgres::ping(&self.postgres)),
            probe("redis", redis_client::ping(self.redis.clone())),
        );
        StoresHealth { postgres, redis }
    }
}

async fn probe<E: std::fmt::Display>(
    store: &'static str,
    ping: impl Future<Output = Result<(), E>>,
) -> Status {
    match tokio::time::timeout(PROBE_TIMEOUT, ping).await {
        Ok(Ok(())) => Status::Up,
        Ok(Err(err)) => {
            tracing::warn!(store, error = %err, "health probe failed");
            Status::Down
        }
        Err(_) => {
            tracing::warn!(store, timeout = ?PROBE_TIMEOUT, "health probe timed out");
            Status::Down
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An address on which nothing listens.
    fn closed_address() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().to_string()
    }

    #[tokio::test]
    async fn a_refused_postgres_connection_is_reported_as_refused() {
        let url = format!("postgres://user:pass@{}/db", closed_address());
        let err = postgres::connect(&url).await.unwrap_err();
        assert!(
            matches!(&err, ConnectError::Postgres(sqlx::Error::Io(io))
                if io.kind() == std::io::ErrorKind::ConnectionRefused),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_refused_redis_connection_is_reported_as_refused() {
        let url = format!("redis://{}", closed_address());
        let err = redis_client::connect(&url).await.err().unwrap();
        assert!(
            matches!(&err, ConnectError::Redis(redis) if redis.is_connection_refusal()),
            "{err}"
        );
    }
}
