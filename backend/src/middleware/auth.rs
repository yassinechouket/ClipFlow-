use axum::{extract::FromRequestParts, http::request::Parts};
use axum_extra::extract::cookie::CookieJar;

use crate::{api::AppState, domain::User, error::ApiError};

/// The logged-in user. A handler that takes this argument is protected: without a valid
/// session the request gets a 401 and the handler does not run.
pub struct CurrentUser(pub User);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_headers(&parts.headers);
        let token = state
            .session_cookie
            .read(&jar)
            .ok_or(ApiError::Unauthenticated)?;
        state
            .stores
            .find_session_user(token.hash())
            .await?
            .map(CurrentUser)
            .ok_or(ApiError::Unauthenticated)
    }
}
