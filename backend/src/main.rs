//! ClipFlow API entry point: load configuration, connect to the data stores, migrate the
//! database, then serve HTTP and process videos until a shutdown signal arrives.

mod api;
mod config;
mod database;
mod domain;
mod error;
mod logging;
mod middleware;
mod security;
mod storage;
mod videos;

use std::{process::ExitCode, time::Duration};

use tokio::{net::TcpListener, sync::oneshot, time::Instant};

use crate::{
    api::AppState,
    config::Config,
    database::DataStores,
    error::ServerError,
    storage::Storage,
    videos::{
        media::MediaTools,
        processor::{ProcessingSignal, VideoProcessor},
    },
};

const MEDIA_TOOLS_TIMEOUT: Duration = Duration::from_secs(20);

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
    let storage = connect_storage(&config).await?;
    MediaTools::new(&config.videos)
        .check(Instant::now() + MEDIA_TOOLS_TIMEOUT)
        .await
        .map_err(ServerError::MediaTools)?;
    let signal = ProcessingSignal::default();
    let processor = VideoProcessor::new(
        stores.clone(),
        storage.clone(),
        &config.videos,
        signal.clone(),
    );
    let app = api::router(AppState::new(
        stores,
        storage,
        signal,
        config.videos.max_upload_bytes,
        config.frontend_origin,
    ));

    let address = format!("{}:{}", config.api_host, config.api_port);
    let listener = TcpListener::bind(&address)
        .await
        .map_err(|source| ServerError::Bind {
            address: address.clone(),
            source,
        })?;
    tracing::info!(%address, "ClipFlow API listening");

    // The processor stops after the server, whether that stops well or not: dropping the
    // sender ends the wait too.
    let (stop_processor, stopped) = oneshot::channel::<()>();
    let processor = tokio::spawn(processor.run(async {
        let _ = stopped.await;
    }));
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    drop(stop_processor);
    if let Err(err) = processor.await {
        tracing::error!(error = %err, "the video processor crashed");
    }
    served.map_err(ServerError::Serve)?;

    tracing::info!("ClipFlow API shut down");
    Ok(())
}

/// Refuses to start with storage that can never work or that is open to everyone. Storage that
/// is only unreachable right now does not stop the rest of ClipFlow from working.
async fn connect_storage(config: &Config) -> Result<Storage, ServerError> {
    let storage = Storage::new(&config.storage).map_err(ServerError::Storage)?;
    match storage.check_bucket().await {
        Ok(()) => tracing::info!("connected to Supabase Storage"),
        Err(err) if err.is_temporary() => {
            tracing::warn!(error = %err, "could not check the storage bucket, starting anyway");
        }
        Err(err) => return Err(ServerError::Storage(err)),
    }
    Ok(storage)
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
