//! Uploading, listing and deleting videos. The files themselves never pass through here.

mod dto;
mod handlers;
#[cfg(test)]
mod tests;

use axum::{
    Router,
    routing::{get, post},
};

use super::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(handlers::list))
        .route("/upload-intents", post(handlers::create_upload_intent))
        .route("/{id}", get(handlers::show).delete(handlers::delete))
        .route("/{id}/complete", post(handlers::complete_upload))
}
