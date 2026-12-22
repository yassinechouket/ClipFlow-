use sqlx::{Connection, PgConnection, PgPool, postgres::PgConnectOptions, postgres::PgPoolOptions};

use super::{CONNECT_TIMEOUT, ConnectError};

/// Proves the server is reachable and accepts the credentials, then opens the pool.
///
/// The check uses one plain connection because the pool retries a refused
/// connection until it times out, and then reports only the timeout.
pub(super) async fn connect(url: &str) -> Result<PgPool, ConnectError> {
    let options: PgConnectOptions = url.parse().map_err(ConnectError::Postgres)?;

    let check = async { PgConnection::connect_with(&options).await?.close().await };
    tokio::time::timeout(CONNECT_TIMEOUT, check)
        .await
        .map_err(|_| ConnectError::Timeout("PostgreSQL"))?
        .map_err(ConnectError::Postgres)?;

    Ok(PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(CONNECT_TIMEOUT)
        .connect_lazy_with(options))
}

pub(super) async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(|_| ())
}
