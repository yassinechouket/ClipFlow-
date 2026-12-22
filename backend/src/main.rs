//! ClipFlow API entry point: load configuration, connect to the data stores,
//! migrate the database, serve HTTP until a shutdown signal arrives.

mod api;
mod config;
mod database;
mod domain;
mod error;
mod logging;
mod middleware;
mod security;

use std::process::ExitCode;

use tokio::net::TcpListener;

use crate::{api::AppState, config::Config, database::DataStores, error::ServerError};

#[tokio::main]
async fn main() -> ExitCode {
    // Logging starts after .env is loaded, so RUST_LOG can be set there; a .env
    // problem is reported once logging works.
    let dotenv = config::load_dotenv();
    logging::init();
    let result = match dotenv {
        Ok(()) => run().await,
        Err(err) => Err(err.into()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = %err, "ClipFlow API stopped with an error");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), ServerError> {
    let config = Config::from_env()?;
    let stores = DataStores::connect(&config).await?;
    stores.migrate().await?;
    let app = api::router(AppState::new(stores, config.frontend_origin));

    let address = format!("{}:{}", config.api_host, config.api_port);
    let listener = TcpListener::bind(&address)
        .await
        .map_err(|source| ServerError::Bind {
            address: address.clone(),
            source,
        })?;
    tracing::info!(%address, "ClipFlow API listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(ServerError::Serve)?;

    tracing::info!("ClipFlow API shut down");
    Ok(())
}

/// Resolves on Ctrl+C, or on SIGTERM where it exists (containers, systemd).
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "could not listen for Ctrl+C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "could not listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
    tracing::info!("shutdown signal received, finishing in-flight requests");
}
