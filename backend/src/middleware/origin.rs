use axum::{
    extract::{Request, State},
    http::header,
    middleware::Next,
    response::Response,
};

use crate::{config::FrontendOrigin, error::ApiError};

/// CSRF protection: a request that can change state must come from the frontend.
///
/// Browsers add `Origin` to every such request and pages cannot forge it. A missing header
/// is refused too, so tools such as curl have to send it.
pub async fn require_frontend_origin(
    State(frontend): State<FrontendOrigin>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let from_frontend = request.headers().get(header::ORIGIN) == Some(frontend.header());
    if request.method().is_safe() || from_frontend {
        Ok(next.run(request).await)
    } else {
        Err(ApiError::ForbiddenOrigin)
    }
}
