use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use axum_extra::extract::cookie::CookieJar;

use super::dto::{CredentialsRequest, UserResponse};
use crate::{
    api::AppState,
    domain::Email,
    error::{ApiError, FieldErrors},
    middleware::auth::CurrentUser,
    security::{password, session::SessionToken},
};

type CredentialsBody = Result<Json<CredentialsRequest>, JsonRejection>;

/// `POST /register`: 201 with the new user. Does not log in.
pub async fn register(
    State(state): State<AppState>,
    body: CredentialsBody,
) -> Result<(StatusCode, Json<UserResponse>), ApiError> {
    let Json(request) = body?;
    let email = Email::parse(&request.email);
    let weakness = password::weakness(&request.password, email.as_ref());
    let (Some(email), None) = (&email, &weakness) else {
        let mut errors = FieldErrors::new();
        if email.is_none() {
            errors.insert("email", "must be a valid email address".to_owned());
        }
        if let Some(weakness) = weakness {
            errors.insert("password", weakness);
        }
        return Err(ApiError::Validation(errors));
    };

    let password_hash = password::hash(request.password).await?;
    let user = state
        .stores
        .create_user(email, &password_hash)
        .await?
        .ok_or(ApiError::EmailTaken)?;
    tracing::info!(user_id = %user.id, "user registered");
    Ok((StatusCode::CREATED, Json(user.into())))
}

/// `POST /login`: 200 with the user, and a new session in the cookie.
///
/// An unknown email and a wrong password get the same answer after the same work, so login
/// does not reveal who is registered.
pub async fn login(
    State(state): State<AppState>,
    jar: CookieJar,
    body: CredentialsBody,
) -> Result<(CookieJar, Json<UserResponse>), ApiError> {
    let Json(request) = body?;
    let credentials = match Email::parse(&request.email) {
        Some(email) => state.stores.find_credentials(&email).await?,
        None => None,
    };
    let (user, password_hash) = credentials
        .map(|found| (found.user, found.password_hash))
        .unzip();
    let matches = password::verify(request.password, password_hash).await?;
    let user = user
        .filter(|_| matches)
        .ok_or(ApiError::InvalidCredentials)?;

    // Always a new token, never one the browser brought: a planted one gains nothing.
    let token = SessionToken::generate()?;
    let replaced = state.session_cookie.read(&jar).map(|old| old.hash());
    state
        .stores
        .create_session(user.id, token.hash(), replaced)
        .await?;
    tracing::info!(user_id = %user.id, "user logged in");
    Ok((
        jar.add(state.session_cookie.issue(token)),
        Json(user.into()),
    ))
}

/// `GET /me`: the logged-in user, or 401.
pub async fn me(CurrentUser(user): CurrentUser) -> Json<UserResponse> {
    Json(user.into())
}

/// `POST /logout`: 204. Works without a valid session too, so an expired cookie can
/// always be cleared.
pub async fn logout(
    State(state): State<AppState>,
    jar: CookieJar,
) -> Result<(StatusCode, CookieJar), ApiError> {
    if let Some(token) = state.session_cookie.read(&jar) {
        state.stores.delete_session(token.hash()).await?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        jar.add(state.session_cookie.clear()),
    ))
}
