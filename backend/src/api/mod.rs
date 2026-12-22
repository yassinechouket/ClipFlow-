//! HTTP interface: routes, middleware and handlers.

mod health;

use axum::{Router, extract::Request, routing::get};
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::{Level, Span};

use crate::{database::DataStores, error::ApiError};

pub fn router(stores: DataStores) -> Router {
    with_defaults(Router::new().route("/health", get(health::health))).with_state(stores)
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
    use std::sync::{Arc, Mutex};

    use axum::{
        body::{Body, to_bytes},
        http::{StatusCode, header},
        response::Response,
    };
    use tower::ServiceExt;

    use super::*;

    #[derive(Clone, Default)]
    struct LogBuffer(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Sends one request and returns the response with what it logged.
    ///
    /// Every test captures logs, not only the one that reads them: tracing decides
    /// once per process whether a log statement is on, so a parallel test without a
    /// subscriber could turn request logging off for the rest.
    async fn send(method: &str, uri: &str) -> (Response, String) {
        let output = LogBuffer::default();
        let writer = output.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(crate::logging::filter(None).0)
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        let response = with_defaults(Router::new().route("/ping", get(|| async { "pong" })))
            .oneshot(request)
            .await
            .unwrap();
        let log = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
        (response, log)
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
