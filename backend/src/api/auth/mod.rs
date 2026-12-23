//! Registration, login, logout and the current user.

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
        .route("/register", post(handlers::register))
        .route("/login", post(handlers::login))
        .route("/me", get(handlers::me))
        .route("/logout", post(handlers::logout))
}
