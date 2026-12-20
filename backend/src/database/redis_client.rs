use std::time::Duration;

use redis::{Client, RedisError, aio::ConnectionManager};

use super::ConnectError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Opens an auto-reconnecting connection and sends a PING, so a bad URL, a
/// wrong password or an unreachable server fail here, at startup.
pub(super) async fn connect(url: &str) -> Result<ConnectionManager, ConnectError> {
    let connect = async {
        let client = Client::open(url)?;
        let manager = client.get_connection_manager().await?;
        ping(manager.clone()).await?;
        Ok(manager)
    };
    tokio::time::timeout(CONNECT_TIMEOUT, connect)
        .await
        .map_err(|_| ConnectError::Timeout("Redis"))?
        .map_err(ConnectError::Redis)
}

pub(super) async fn ping(mut connection: ConnectionManager) -> Result<(), RedisError> {
    let _pong: String = redis::cmd("PING").query_async(&mut connection).await?;
    Ok(())
}
