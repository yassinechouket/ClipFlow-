//! Connections to ClipFlow's data stores: PostgreSQL (application data) and
//! Redis (background jobs, from a later milestone).
//!
//! Callers get one value, [`DataStores`], that is connected and verified at
//! startup and can report the health of every store.

mod postgres;
mod redis_client;

use std::time::Duration;

use serde::Serialize;
use thiserror::Error;

use crate::config::Config;

/// How long a health probe may take before the store counts as down.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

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
