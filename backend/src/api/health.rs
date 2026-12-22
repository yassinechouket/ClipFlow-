use axum::{Json, extract::State, http::StatusCode};
use serde::Serialize;

use super::AppState;
use crate::database::StoresHealth;

#[derive(Serialize)]
pub struct HealthResponse {
    /// `ok` when every dependency is up, `degraded` otherwise.
    status: &'static str,
    service: &'static str,
    version: &'static str,
    dependencies: StoresHealth,
}

/// `GET /health`: 200 when the API and all its stores are up, 503 when the
/// API is running but a store is down. The body has the same shape either way.
pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    let dependencies = state.stores.health().await;
    let (status_code, status) = if dependencies.all_up() {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "degraded")
    };
    let body = HealthResponse {
        status,
        service: "clipflow-api",
        version: env!("CARGO_PKG_VERSION"),
        dependencies,
    };
    (status_code, Json(body))
}
