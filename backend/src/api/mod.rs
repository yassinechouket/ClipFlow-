//! HTTP interface: routes, middleware and handlers.

mod auth;
mod health;
mod videos;

use axum::{
    Router,
    extract::{DefaultBodyLimit, Request},
    http::{HeaderValue, Method, header},
    middleware::from_fn_with_state,
    routing::get,
};
use tower_http::{
    cors::CorsLayer,
    set_header::SetResponseHeaderLayer,
    trace::{DefaultOnResponse, TraceLayer},
};
use tracing::{Level, Span};

use crate::{
    config::FrontendOrigin, database::DataStores, error::ApiError,
    middleware::origin::require_frontend_origin, security::session::SessionCookie,
    storage::Storage, videos::processor::ProcessingSignal,
};

/// Every JSON body is a small form: video files go straight to storage.
const MAX_BODY_BYTES: usize = 16 * 1024;

/// What handlers and extractors share.
#[derive(Clone)]
pub struct AppState {
    pub stores: DataStores,
    pub storage: Storage,
    pub processing: ProcessingSignal,
    pub max_upload_bytes: i64,
    pub session_cookie: SessionCookie,
    frontend_origin: FrontendOrigin,
}

impl AppState {
    pub fn new(
        stores: DataStores,
        storage: Storage,
        processing: ProcessingSignal,
        max_upload_bytes: i64,
        frontend_origin: FrontendOrigin,
    ) -> Self {
        Self {
            stores,
            storage,
            processing,
            max_upload_bytes,
            session_cookie: SessionCookie::new(&frontend_origin),
            frontend_origin,
        }
    }
}

pub fn router(state: AppState) -> Router {
    let v1 = Router::new()
        .nest("/auth", auth::routes())
        .nest("/videos", videos::routes())
        // These answers belong to one user: no cache may keep them.
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(from_fn_with_state(
            state.frontend_origin.clone(),
            require_frontend_origin,
        ));
    let routes = Router::new()
        .route("/health", get(health::health))
        .nest("/api/v1", v1);
    // CORS goes last: it must wrap the 405 fallback, which would otherwise answer the
    // browser's preflight requests, and the errors, which the page must be able to read.
    with_defaults(routes)
        .layer(cors(&state.frontend_origin))
        .with_state(state)
}

/// Lets the frontend's pages, and no others, call the API directly with cookies. Requests
/// through the Next.js proxy are same-origin and do not need it.
fn cors(frontend: &FrontendOrigin) -> CorsLayer {
    CorsLayer::new()
        .allow_origin(frontend.header().clone())
        .allow_credentials(true)
        .allow_methods([Method::GET, Method::POST, Method::DELETE])
        .allow_headers([header::CONTENT_TYPE])
}

/// What every route gets: JSON errors for unmatched requests, and request logging.
fn with_defaults<S: Clone + Send + Sync + 'static>(routes: Router<S>) -> Router<S> {
    routes
        .fallback(async || ApiError::NotFound)
        .method_not_allowed_fallback(async || ApiError::MethodNotAllowed)
        .layer(
            // tower-http logs at DEBUG unless told otherwise, which the default filter hides.
            TraceLayer::new_for_http()
                .make_span_with(request_span)
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
}

/// Leaves out the query string, which can carry secrets such as OAuth codes.
fn request_span(request: &Request) -> Span {
    tracing::info_span!("request", method = %request.method(), path = request.uri().path())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, to_bytes},
        http::{StatusCode, header},
        response::Response,
    };
    use tower::ServiceExt;

    use super::*;
    use crate::logging::capture::CapturedLog;

    /// Sends one request and returns the response with what it logged.
    async fn send(method: &str, uri: &str) -> (Response, String) {
        let log = CapturedLog::start(crate::logging::filter(None).0);
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        let response = with_defaults(Router::new().route("/ping", get(|| async { "pong" })))
            .oneshot(request)
            .await
            .unwrap();
        (response, log.text())
    }

    async fn body(response: Response) -> String {
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn an_unknown_path_gets_a_json_404() {
        let (response, _) = send("GET", "/nope").await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(body(response).await.contains(r#""error":"not_found""#));
    }

    #[tokio::test]
    async fn a_wrong_method_gets_a_json_405() {
        let (response, _) = send("POST", "/ping").await;
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert!(response.headers().contains_key(header::ALLOW));
        let body = body(response).await;
        assert!(body.contains(r#""error":"method_not_allowed""#), "{body:?}");
    }

    #[tokio::test]
    async fn requests_are_logged_with_the_default_filter() {
        let (_, log) = send("GET", "/ping?code=oauth-secret").await;
        assert!(log.contains("/ping") && log.contains("200"), "{log:?}");
        assert!(
            !log.contains("oauth-secret"),
            "query strings can hold secrets"
        );
    }
}
