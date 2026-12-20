mod health;

use axum::{Router, routing::get};
use tower_http::trace::TraceLayer;

use crate::{database::DataStores, error::ApiError};

pub fn router(stores: DataStores) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .fallback(not_found)
        .layer(TraceLayer::new_for_http())
        .with_state(stores)
}

async fn not_found() -> ApiError {
    ApiError::NotFound
}
