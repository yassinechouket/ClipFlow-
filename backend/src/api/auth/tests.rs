//! Drives the whole router over HTTP requests, against a real PostgreSQL.
//!
//! `#[sqlx::test]` gives every test its own new database with all migrations applied, on
//! the server `DATABASE_URL` points to, and drops it when the test passes.

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use tracing_subscriber::EnvFilter;

use crate::{
    api::{self, AppState},
    config::{FrontendOrigin, StorageConfig},
    database::DataStores,
    logging::capture::CapturedLog,
    storage::Storage,
    videos::processor::ProcessingSignal,
};

const FRONTEND: &str = "http://localhost:3000";
const ALICE: &str = "alice@example.com";
const BOB: &str = "bob@example.com";
const PASSWORD: &str = "strong-password";

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("not JSON: {:?}", self.text))
    }

    fn set_cookie(&self) -> &str {
        self.headers[header::SET_COOKIE].to_str().unwrap()
    }

    /// The cookie as the browser sends it back: `name=value`.
    fn cookie(&self) -> String {
        self.set_cookie().split(';').next().unwrap().to_owned()
    }

    #[track_caller]
    fn assert_error(&self, status: StatusCode, code: &str) {
        assert_eq!(self.status, status, "{}", self.text);
        assert_eq!(self.json()["error"], code);
    }
}

struct Api {
    router: Router,
    log: CapturedLog,
}

impl Api {
    fn new(pool: &PgPool) -> Self {
        Self::with_frontend(pool, FRONTEND)
    }

    fn with_frontend(pool: &PgPool, origin: &str) -> Self {
        let state = AppState::new(
            DataStores::with_postgres_only(pool.clone()),
            Storage::new(&StorageConfig::unreachable()).unwrap(),
            ProcessingSignal::default(),
            1,
            FrontendOrigin::parse(origin).unwrap(),
        );
        Self {
            router: api::router(state),
            log: CapturedLog::start(EnvFilter::new("trace")),
        }
    }

    async fn send(&self, request: Request<Body>) -> Answer {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, 64 * 1024).await.unwrap();
        Answer {
            status: parts.status,
            headers: parts.headers,
            text: String::from_utf8(bytes.to_vec()).unwrap(),
        }
    }

    async fn post(&self, path: &str, cookie: Option<&str>, body: &Value) -> Answer {
        let mut request = Request::post(path)
            .header(header::ORIGIN, FRONTEND)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        self.send(request.body(Body::from(body.to_string())).unwrap())
            .await
    }

    async fn register(&self, email: &str, password: &str) -> Answer {
        let body = json!({ "email": email, "password": password });
        self.post("/api/v1/auth/register", None, &body).await
    }

    async fn login(&self, email: &str, password: &str) -> Answer {
        self.login_with_cookie(email, password, None).await
    }

    async fn login_with_cookie(&self, email: &str, password: &str, cookie: Option<&str>) -> Answer {
        let body = json!({ "email": email, "password": password });
        self.post("/api/v1/auth/login", cookie, &body).await
    }

    async fn logout(&self, cookie: Option<&str>) -> Answer {
        self.post("/api/v1/auth/logout", cookie, &Value::Null).await
    }

    async fn me(&self, cookie: Option<&str>) -> Answer {
        let mut request = Request::get("/api/v1/auth/me");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        self.send(request.body(Body::empty()).unwrap()).await
    }

    /// Registers and logs in; returns the session cookie.
    async fn new_session(&self, email: &str) -> String {
        let registered = self.register(email, PASSWORD).await;
        assert_eq!(registered.status, StatusCode::CREATED);
        let login = self.login(email, PASSWORD).await;
        assert_eq!(login.status, StatusCode::OK);
        login.cookie()
    }
}

async fn count(pool: &PgPool, table: &'static str) -> i64 {
    let query = match table {
        "users" => "SELECT count(*) FROM users",
        "user_sessions" => "SELECT count(*) FROM user_sessions",
        _ => panic!("unknown table {table}"),
    };
    sqlx::query_scalar(query).fetch_one(pool).await.unwrap()
}

async fn expire_all_sessions(pool: &PgPool) {
    sqlx::query(
        "UPDATE user_sessions
         SET created_at = now() - interval '8 days', expires_at = now() - interval '1 second'",
    )
    .execute(pool)
    .await
    .unwrap();
}

// Registration

#[sqlx::test]
async fn registering_returns_only_safe_user_information(pool: PgPool) {
    let answer = Api::new(&pool).register(ALICE, PASSWORD).await;

    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
    let user = answer.json();
    assert_eq!(user["email"], ALICE);
    let keys: Vec<_> = user.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["created_at", "email", "id"]);
    assert!(!answer.headers.contains_key(header::SET_COOKIE));
}

#[sqlx::test]
async fn the_password_is_stored_as_an_argon2id_hash(pool: PgPool) {
    Api::new(&pool).register(ALICE, PASSWORD).await;

    let stored: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE email = $1")
        .bind(ALICE)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(stored.starts_with("$argon2id$"), "{stored}");
    assert!(!stored.contains(PASSWORD));
}

#[sqlx::test]
async fn an_invalid_email_is_refused(pool: PgPool) {
    let answer = Api::new(&pool).register("not-an-email", PASSWORD).await;

    answer.assert_error(StatusCode::UNPROCESSABLE_ENTITY, "validation_failed");
    assert!(answer.json()["fields"]["email"].is_string());
    assert!(answer.json()["fields"].get("password").is_none());
    assert_eq!(count(&pool, "users").await, 0);
}

#[sqlx::test]
async fn a_weak_password_is_refused(pool: PgPool) {
    let answer = Api::new(&pool).register(ALICE, "short").await;

    answer.assert_error(StatusCode::UNPROCESSABLE_ENTITY, "validation_failed");
    assert!(answer.json()["fields"]["password"].is_string());
    assert!(answer.json()["fields"].get("email").is_none());
    assert_eq!(count(&pool, "users").await, 0);
}

#[sqlx::test]
async fn a_registered_email_is_refused_in_any_letter_case(pool: PgPool) {
    let api = Api::new(&pool);
    api.register(ALICE, PASSWORD).await;

    let answer = api.register("Alice@Example.com", "another-password").await;

    answer.assert_error(StatusCode::CONFLICT, "email_taken");
    assert_eq!(count(&pool, "users").await, 1);
    assert_eq!(api.login(ALICE, PASSWORD).await.status, StatusCode::OK);
}

#[sqlx::test]
async fn simultaneous_registrations_create_one_account(pool: PgPool) {
    let api = Api::new(&pool);

    let (first, second) =
        tokio::join!(api.register(ALICE, PASSWORD), api.register(ALICE, PASSWORD));

    let mut statuses = [first.status, second.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::CREATED, StatusCode::CONFLICT]);
}

#[sqlx::test]
async fn a_malformed_body_gets_a_json_error_that_does_not_quote_it(pool: PgPool) {
    let api = Api::new(&pool);

    let body = json!({ "email": ALICE, "password": 987654321 });
    let answer = api.post("/api/v1/auth/register", None, &body).await;
    answer.assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid_body");
    assert!(!answer.text.contains("987654321"));

    let body = json!({ "email": ALICE, "password": "x".repeat(20_000) });
    let answer = api.post("/api/v1/auth/register", None, &body).await;
    answer.assert_error(StatusCode::PAYLOAD_TOO_LARGE, "invalid_body");
}

// Login

#[sqlx::test]
async fn logging_in_sets_a_protected_session_cookie(pool: PgPool) {
    let api = Api::new(&pool);
    api.register(ALICE, PASSWORD).await;

    let answer = api.login("  ALICE@example.com", PASSWORD).await;

    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(answer.json()["email"], ALICE);
    assert_eq!(answer.headers[header::CACHE_CONTROL], "no-store");
    let cookie = answer.cookie();
    let (_, token) = cookie.split_once('=').unwrap();
    assert!(
        !answer.text.contains(token),
        "the cookie is its only carrier"
    );
    let attributes: Vec<_> = answer.set_cookie().split("; ").skip(1).collect();
    for expected in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=604800"] {
        assert!(attributes.contains(&expected), "{attributes:?}");
    }
    assert!(!attributes.contains(&"Secure"), "plain HTTP on localhost");
}

#[sqlx::test]
async fn an_https_frontend_gets_a_secure_cookie_that_works(pool: PgPool) {
    let origin = "https://app.example.com";
    let api = Api::with_frontend(&pool, origin);
    let post = |path: &str| {
        let body = json!({ "email": ALICE, "password": PASSWORD }).to_string();
        Request::post(path)
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    api.send(post("/api/v1/auth/register")).await;

    let login = api.send(post("/api/v1/auth/login")).await;

    assert!(login.cookie().starts_with("__Host-"), "{}", login.cookie());
    assert!(login.set_cookie().split("; ").any(|part| part == "Secure"));
    assert_eq!(api.me(Some(&login.cookie())).await.status, StatusCode::OK);
}

#[sqlx::test]
async fn only_the_hash_of_the_token_is_stored(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;
    let (_, token) = cookie.split_once('=').unwrap();

    let stored: Vec<u8> = sqlx::query_scalar("SELECT session_token_hash FROM user_sessions")
        .fetch_one(&pool)
        .await
        .unwrap();

    assert_eq!(stored, Sha256::digest(token).to_vec());
}

#[sqlx::test]
async fn a_wrong_password_and_an_unknown_email_get_the_same_answer(pool: PgPool) {
    let api = Api::new(&pool);
    api.register(ALICE, PASSWORD).await;

    let wrong_password = api.login(ALICE, "wrong-password").await;
    let unknown_email = api.login(BOB, PASSWORD).await;
    let invalid_email = api.login("not-an-email", PASSWORD).await;

    for answer in [&wrong_password, &unknown_email, &invalid_email] {
        answer.assert_error(StatusCode::UNAUTHORIZED, "invalid_credentials");
        assert!(!answer.headers.contains_key(header::SET_COOKIE));
        assert_eq!(answer.text, wrong_password.text);
    }
    assert_eq!(count(&pool, "user_sessions").await, 0);
}

#[sqlx::test]
async fn logging_in_never_adopts_the_token_the_browser_brought(pool: PgPool) {
    let api = Api::new(&pool);
    api.register(ALICE, PASSWORD).await;
    let planted = "clipflow_session=chosen-by-an-attacker";

    let first = api.login_with_cookie(ALICE, PASSWORD, Some(planted)).await;
    let second = api
        .login_with_cookie(ALICE, PASSWORD, Some(&first.cookie()))
        .await;

    let me = async |cookie: &str| api.me(Some(cookie)).await.status;
    assert_eq!(me(planted).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        me(&first.cookie()).await,
        StatusCode::UNAUTHORIZED,
        "replaced"
    );
    assert_eq!(me(&second.cookie()).await, StatusCode::OK);
}

#[sqlx::test]
async fn logging_in_removes_expired_sessions_and_keeps_other_devices(pool: PgPool) {
    let api = Api::new(&pool);
    api.new_session(ALICE).await;
    expire_all_sessions(&pool).await;

    let laptop = api.login(ALICE, PASSWORD).await.cookie();
    let phone = api.login(ALICE, PASSWORD).await.cookie();

    assert_eq!(count(&pool, "user_sessions").await, 2);
    assert_eq!(api.me(Some(&laptop)).await.status, StatusCode::OK);
    assert_eq!(api.me(Some(&phone)).await.status, StatusCode::OK);
}

// Sessions

#[sqlx::test]
async fn me_returns_the_logged_in_user(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;

    let answer = api.me(Some(&cookie)).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json()["email"], ALICE);
    let keys: Vec<_> = answer.json().as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["created_at", "email", "id"]);
}

#[sqlx::test]
async fn a_protected_endpoint_refuses_a_missing_or_invalid_session(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;
    let altered = format!("{cookie}x");
    let stored_hash: Vec<u8> = sqlx::query_scalar("SELECT session_token_hash FROM user_sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    let hex: String = stored_hash
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let stolen_hash = format!("clipflow_session={hex}");

    for cookie in [
        None,
        Some("clipflow_session="),
        Some(&*altered),
        Some(&*stolen_hash),
    ] {
        let answer = api.me(cookie).await;
        answer.assert_error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
}

#[sqlx::test]
async fn an_expired_session_is_refused(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;
    expire_all_sessions(&pool).await;

    let answer = api.me(Some(&cookie)).await;

    answer.assert_error(StatusCode::UNAUTHORIZED, "unauthenticated");
}

#[sqlx::test]
async fn logging_out_ends_the_session_and_clears_the_cookie(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;

    let answer = api.logout(Some(&cookie)).await;

    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let cleared = answer.set_cookie();
    assert!(cleared.starts_with("clipflow_session=;"), "{cleared}");
    for expected in ["Max-Age=0", "Path=/", "HttpOnly"] {
        assert!(
            cleared.split("; ").any(|part| part == expected),
            "{cleared}"
        );
    }
    assert_eq!(count(&pool, "user_sessions").await, 0);
    api.me(Some(&cookie))
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthenticated");
}

#[sqlx::test]
async fn logging_out_without_a_session_succeeds(pool: PgPool) {
    let api = Api::new(&pool);
    assert_eq!(api.logout(None).await.status, StatusCode::NO_CONTENT);
    let unknown = Some("clipflow_session=unknown");
    assert_eq!(api.logout(unknown).await.status, StatusCode::NO_CONTENT);
}

#[sqlx::test]
async fn deleting_a_user_ends_their_sessions(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;

    sqlx::query("DELETE FROM users")
        .execute(&pool)
        .await
        .unwrap();

    assert_eq!(count(&pool, "user_sessions").await, 0);
    assert_eq!(api.me(Some(&cookie)).await.status, StatusCode::UNAUTHORIZED);
}

// Authorization. The session is the only resource a user owns so far.

#[sqlx::test]
async fn a_user_reaches_only_their_own_account_and_session(pool: PgPool) {
    let api = Api::new(&pool);
    let alice = api.new_session(ALICE).await;
    let bob = api.new_session(BOB).await;

    assert_eq!(api.me(Some(&alice)).await.json()["email"], ALICE);
    assert_eq!(api.me(Some(&bob)).await.json()["email"], BOB);

    api.logout(Some(&alice)).await;

    assert_eq!(api.me(Some(&alice)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(api.me(Some(&bob)).await.json()["email"], BOB);
}

// Cross-site requests

#[sqlx::test]
async fn state_changes_from_another_site_are_refused(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;

    for origin in [
        None,
        Some("https://evil.example"),
        Some("http://localhost:3001"),
        Some("http://localhost:3000.evil.example"),
        Some("null"),
    ] {
        let mut request =
            Request::post("/api/v1/auth/logout").header(header::COOKIE, cookie.as_str());
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        let answer = api.send(request.body(Body::empty()).unwrap()).await;
        answer.assert_error(StatusCode::FORBIDDEN, "forbidden_origin");
    }
    assert_eq!(api.me(Some(&cookie)).await.status, StatusCode::OK);
}

#[sqlx::test]
async fn cors_admits_only_the_frontend(pool: PgPool) {
    let api = Api::new(&pool);
    let preflight = |origin: &str| {
        Request::builder()
            .method(Method::OPTIONS)
            .uri("/api/v1/auth/login")
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
            .body(Body::empty())
            .unwrap()
    };

    let allowed = api.send(preflight(FRONTEND)).await;
    assert_eq!(allowed.status, StatusCode::OK);
    assert_eq!(
        allowed.headers[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        FRONTEND
    );
    assert_eq!(
        allowed.headers[header::ACCESS_CONTROL_ALLOW_CREDENTIALS],
        "true"
    );

    // The browser compares this header with the page's origin and blocks on a mismatch.
    let other = api.send(preflight("https://evil.example")).await;
    let admitted = other.headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    assert!(
        admitted.is_none_or(|origin| origin == FRONTEND),
        "{admitted:?}"
    );
}

// Leaks

#[sqlx::test]
async fn a_database_failure_is_not_described_to_the_client(pool: PgPool) {
    let api = Api::new(&pool);
    sqlx::query("DROP TABLE users CASCADE")
        .execute(&pool)
        .await
        .unwrap();

    let answer = api.login(ALICE, PASSWORD).await;

    answer.assert_error(StatusCode::INTERNAL_SERVER_ERROR, "internal_error");
    assert!(!answer.text.contains("users"), "{}", answer.text);
    assert!(
        api.log.text().contains("does not exist"),
        "the cause is logged"
    );
}

#[sqlx::test]
async fn passwords_and_tokens_are_never_logged_even_at_trace_level(pool: PgPool) {
    let api = Api::new(&pool);
    let cookie = api.new_session(ALICE).await;
    api.me(Some(&cookie)).await;
    api.login(ALICE, "wrong-password").await;
    api.logout(Some(&cookie)).await;

    let log = api.log.text();
    let (_, token) = cookie.split_once('=').unwrap();
    assert!(log.contains("user logged in"), "{log}");
    for secret in [PASSWORD, "wrong-password", token, "$argon2id$"] {
        assert!(!log.contains(secret), "{secret:?} was logged");
    }
}
