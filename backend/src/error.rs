//! Error types at the two edges of the process: fatal server errors, and errors
//! returned to HTTP clients.

use axum::{
    Json,
    extract::rejection::JsonRejection,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use thiserror::Error;

use crate::{config::ConfigError, database::ConnectError, security::password::PasswordError};

/// Stops the process: logged once by `main`, then the process exits non-zero.
#[derive(Debug, Error)]
pub enum ServerError {
    #[error("invalid configuration: {0}")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error("could not migrate the database: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("could not bind to {address}: {source}")]
    Bind {
        address: String,
        source: std::io::Error,
    },
    #[error("HTTP server error: {0}")]
    Serve(std::io::Error),
}

/// An error a handler returns; rendered as `{"error": code, "message": text}`, plus
/// `"fields"` for a validation error.
#[derive(Debug, Error)]
pub enum ApiError {
    #[error("no route matches this path")]
    NotFound,
    #[error("this path does not support this method")]
    MethodNotAllowed,
    /// Carries the status only: the parser's message can quote the body, passwords included.
    #[error("the request body is not the JSON this endpoint expects")]
    InvalidBody(StatusCode),
    #[error("some fields are not valid")]
    Validation(FieldErrors),
    #[error("an account with this email already exists")]
    EmailTaken,
    #[error("wrong email or password")]
    InvalidCredentials,
    #[error("you are not logged in")]
    Unauthenticated,
    #[error("this request did not come from the ClipFlow frontend")]
    ForbiddenOrigin,
    /// The cause is logged, and never sent to the client.
    #[error("something went wrong, try again later")]
    Internal(#[source] InternalError),
}

/// What is wrong with each field of a request, worded to follow the field's name.
#[derive(Debug, Serialize)]
pub struct FieldErrors {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

#[derive(Debug, Error)]
pub enum InternalError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Password(#[from] PasswordError),
    #[error("could not generate a session token: {0}")]
    Random(#[from] getrandom::Error),
}

impl<E: Into<InternalError>> From<E> for ApiError {
    fn from(err: E) -> Self {
        ApiError::Internal(err.into())
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        ApiError::InvalidBody(rejection.status())
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fields: Option<FieldErrors>,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let message = self.to_string();
        let mut fields = None;
        let (status, code) = match self {
            ApiError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            ApiError::MethodNotAllowed => (StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed"),
            ApiError::InvalidBody(status) => (status, "invalid_body"),
            ApiError::Validation(errors) => {
                fields = Some(errors);
                (StatusCode::UNPROCESSABLE_ENTITY, "validation_failed")
            }
            ApiError::EmailTaken => (StatusCode::CONFLICT, "email_taken"),
            ApiError::InvalidCredentials => (StatusCode::UNAUTHORIZED, "invalid_credentials"),
            ApiError::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
            ApiError::ForbiddenOrigin => (StatusCode::FORBIDDEN, "forbidden_origin"),
            ApiError::Internal(cause) => {
                tracing::error!(error = %cause, "request failed");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
            }
        };
        let body = ErrorBody {
            error: code,
            message,
            fields,
        };
        (status, Json(body)).into_response()
    }
}
