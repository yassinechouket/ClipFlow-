use redis::{
    AsyncConnectionConfig, Client, RedisError,
    aio::{ConnectionLike, ConnectionManager},
};

use super::{CONNECT_TIMEOUT, ConnectError};

/// Proves the server is reachable and accepts the password, then opens an
/// auto-reconnecting connection.
///
/// The check uses one plain connection because the auto-reconnecting one retries
/// every failure, even a wrong password, for about ten seconds.
pub(super) async fn connect(url: &str) -> Result<ConnectionManager, ConnectError> {
    let connect = async {
        let client = Client::open(url)?;
        // CONNECT_TIMEOUT is the only limit: the client's own one-second limit is shorter
        // than Windows takes to report a refused connection.
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(None)
            .set_response_timeout(None);
        ping(
            client
                .get_multiplexed_async_connection_with_config(&config)
                .await?,
        )
        .await?;
        client.get_connection_manager().await
    };
    tokio::time::timeout(CONNECT_TIMEOUT, connect)
        .await
        .map_err(|_| ConnectError::Timeout("Redis"))?
        .map_err(ConnectError::Redis)
}

pub(super) async fn ping(mut connection: impl ConnectionLike) -> Result<(), RedisError> {
    let _pong: String = redis::cmd("PING").query_async(&mut connection).await?;
    Ok(())
}
