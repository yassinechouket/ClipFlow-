use std::time::Duration;

use sqlx::{PgPool, postgres::PgPoolOptions};

use super::ConnectError;

/// Opens the pool; `connect` establishes one connection, so a bad URL,
/// wrong credentials or an unreachable server fail here, at startup.
pub(super) async fn connect(url: &str) -> Result<PgPool, ConnectError> {
    PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url)
        .await
        .map_err(ConnectError::Postgres)
}

pub(super) async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(|_| ())
}
