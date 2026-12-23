//! Drives the video API and the processor against a real PostgreSQL, real FFmpeg and FFprobe,
//! and a fake Supabase that answers like the real one.

use std::{
    path::PathBuf,
    process::Command,
    sync::{LazyLock, OnceLock},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

use crate::{
    api::{self, AppState},
    config::{FrontendOrigin, VideoConfig},
    database::DataStores,
    logging::capture::CapturedLog,
    security::session::SessionToken,
    storage::fake::{FakeSupabase, SERVICE_KEY, TOKEN_CANARY},
    videos::processor::{ProcessingSignal, VideoProcessor},
};

const FRONTEND: &str = "http://localhost:3000";
const MAX_BYTES: i64 = 5_000_000;
const INTENTS: &str = "/api/v1/videos/upload-intents";

fn tool(variable: &str, default: &str) -> PathBuf {
    dotenvy::var(variable).unwrap_or(default.to_owned()).into()
}

/// Makes a file with FFmpeg and returns its content.
fn generate(extension: &str, args: &[&str]) -> Vec<u8> {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(format!("sample.{extension}"));
    let made = Command::new(tool("FFMPEG_PATH", "ffmpeg"))
        .args(["-nostdin", "-v", "error"])
        .args(args)
        .arg(&file)
        .output()
        .expect("these tests need FFmpeg, see the README");
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    std::fs::read(file).unwrap()
}

const PICTURE: [&str; 4] = [
    "-f",
    "lavfi",
    "-i",
    "testsrc2=size=320x180:rate=10:duration=2",
];
const SOUND: [&str; 4] = ["-f", "lavfi", "-i", "sine=duration=2"];

/// Two seconds, 320x180, H.264 and AAC.
fn mp4() -> Vec<u8> {
    static MP4: OnceLock<Vec<u8>> = OnceLock::new();
    let codecs = ["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"];
    MP4.get_or_init(|| generate("mp4", &[&PICTURE[..], &SOUND, &codecs].concat()))
        .clone()
}

struct Answer {
    status: StatusCode,
    text: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("not JSON: {:?}", self.text))
    }

    #[track_caller]
    fn assert_error(&self, status: StatusCode, code: &str) {
        assert_eq!(self.status, status, "{}", self.text);
        assert_eq!(self.json()["error"], code);
    }
}

struct App {
    router: Router,
    pool: PgPool,
    stores: DataStores,
    supabase: FakeSupabase,
    signal: ProcessingSignal,
    config: VideoConfig,
    log: CapturedLog,
}

impl App {
    async fn new(pool: &PgPool) -> Self {
        let log = CapturedLog::start(EnvFilter::new("trace"));
        let supabase = FakeSupabase::start().await;
        let stores = DataStores::with_postgres_only(pool.clone());
        let signal = ProcessingSignal::default();
        let state = AppState::new(
            stores.clone(),
            supabase.storage(),
            signal.clone(),
            MAX_BYTES,
            FrontendOrigin::parse(FRONTEND).unwrap(),
        );
        Self {
            router: api::router(state),
            pool: pool.clone(),
            stores,
            supabase,
            signal,
            config: VideoConfig {
                max_upload_bytes: MAX_BYTES,
                max_duration: Duration::from_secs(10),
                processing_timeout: Duration::from_secs(60),
                ffmpeg: tool("FFMPEG_PATH", "ffmpeg"),
                ffprobe: tool("FFPROBE_PATH", "ffprobe"),
            },
            log,
        }
    }

    fn processor(&self) -> VideoProcessor {
        VideoProcessor::new(
            self.stores.clone(),
            self.supabase.storage(),
            &self.config,
            self.signal.clone(),
        )
    }

    /// Processes what is in the queue. Returns how many videos that were.
    async fn process_all(&self) -> usize {
        let processor = self.processor();
        let mut count = 0;
        while let Some(video) = processor.claim().await {
            processor.process(&video).await;
            count += 1;
        }
        count
    }

    /// A user with a session. Skips the login, which is slow by design and tested elsewhere.
    async fn user(&self, email: &str) -> User<'_> {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, password_hash) VALUES ($1, 'none') RETURNING id",
        )
        .bind(email)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let origin = FrontendOrigin::parse(FRONTEND).unwrap();
        let token = SessionToken::generate().unwrap();
        self.stores
            .create_session(id, token.hash(), None)
            .await
            .unwrap();
        let cookie = crate::security::session::SessionCookie::new(&origin).issue(token);
        User {
            app: self,
            id,
            cookie: format!("{}={}", cookie.name(), cookie.value()),
        }
    }

    async fn send(&self, method: Method, path: &str, cookie: &str, body: &Value) -> Answer {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::ORIGIN, FRONTEND)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookie)
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        Answer { status, text }
    }

    async fn row_count(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM videos")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

struct User<'a> {
    app: &'a App,
    id: Uuid,
    cookie: String,
}

impl User<'_> {
    async fn call(&self, method: Method, path: &str) -> Answer {
        self.app
            .send(method, path, &self.cookie, &Value::Null)
            .await
    }

    async fn intent(&self, filename: &str, mime_type: &str, file_size: i64) -> Answer {
        let body = json!({ "filename": filename, "mime_type": mime_type, "file_size": file_size });
        self.app
            .send(Method::POST, INTENTS, &self.cookie, &body)
            .await
    }

    /// Announces a file and uploads it exactly as the answer says. Returns the video's id.
    async fn upload(&self, mime_type: &str, content: Vec<u8>) -> String {
        let size = i64::try_from(content.len()).unwrap();
        let intent = self.intent("clip.mp4", mime_type, size).await;
        assert_eq!(intent.status, StatusCode::CREATED, "{}", intent.text);
        assert_eq!(put(&intent.json(), content).await, StatusCode::OK);
        intent.json()["video_id"].as_str().unwrap().to_owned()
    }

    async fn complete(&self, id: &str) -> Answer {
        self.call(Method::POST, &format!("/api/v1/videos/{id}/complete"))
            .await
    }

    async fn show(&self, id: &str) -> Answer {
        self.call(Method::GET, &format!("/api/v1/videos/{id}"))
            .await
    }

    async fn delete(&self, id: &str) -> Answer {
        self.call(Method::DELETE, &format!("/api/v1/videos/{id}"))
            .await
    }

    /// Uploads, completes and processes a file. Returns the video as its owner sees it.
    async fn process(&self, mime_type: &str, content: Vec<u8>) -> Value {
        let id = self.upload(mime_type, content).await;
        assert_eq!(self.complete(&id).await.status, StatusCode::OK);
        assert_eq!(self.app.process_all().await, 1);
        self.show(&id).await.json()
    }
}

/// Plays the browser: only what the intent says, no credentials.
async fn put(intent: &Value, content: Vec<u8>) -> StatusCode {
    static BROWSER: LazyLock<reqwest::Client> = LazyLock::new(reqwest::Client::new);
    let method = intent["upload_method"].as_str().unwrap().parse().unwrap();
    let mut request = BROWSER
        .request(method, intent["upload_url"].as_str().unwrap())
        // A connection of its own: each test has its own runtime.
        .header(header::CONNECTION, "close");
    for (name, value) in intent["upload_headers"].as_object().unwrap() {
        request = request.header(name, value.as_str().unwrap());
    }
    request.body(content).send().await.unwrap().status()
}

#[track_caller]
fn assert_failed(video: &Value, reason: &str) {
    assert_eq!(video["status"], "FAILED", "{video}");
    let actual = video["failure_reason"].as_str().unwrap();
    assert!(actual.contains(reason), "{actual:?}");
    assert_eq!(video["thumbnail_url"], Value::Null);
}

// Upload intents

#[sqlx::test]
async fn every_video_endpoint_needs_a_session(pool: PgPool) {
    let app = App::new(&pool).await;
    let video = format!("/api/v1/videos/{}", Uuid::new_v4());
    let body = json!({ "filename": "a.mp4", "mime_type": "video/mp4", "file_size": 1 });
    for (method, path) in [
        (Method::POST, INTENTS.to_owned()),
        (Method::POST, format!("{video}/complete")),
        (Method::GET, "/api/v1/videos".to_owned()),
        (Method::GET, video.clone()),
        (Method::DELETE, video),
    ] {
        let answer = app.send(method, &path, "", &body).await;
        answer.assert_error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    assert_eq!(app.row_count().await, 0);
}

#[sqlx::test]
async fn an_intent_authorizes_one_upload_to_an_unpredictable_private_path(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;

    let answer = alice
        .intent(" rust-introduction.mp4 ", "video/mp4", 25_000)
        .await;

    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
    let intent = answer.json();
    let id = intent["video_id"].as_str().unwrap();
    let path = format!(
        "/object/upload/sign/videos/{}/{id}/original.mp4?token=",
        alice.id
    );
    assert!(
        intent["upload_url"].as_str().unwrap().contains(&path),
        "{intent}"
    );
    assert_eq!(intent["upload_method"], "PUT");
    assert_eq!(
        intent["upload_headers"],
        json!({ "content-type": "video/mp4" })
    );
    let expires_at: chrono::DateTime<chrono::Utc> =
        intent["expires_at"].as_str().unwrap().parse().unwrap();
    assert!(expires_at > chrono::Utc::now());
    assert!(!answer.text.contains(SERVICE_KEY));

    let video = alice.show(id).await.json();
    assert_eq!(video["status"], "PENDING_UPLOAD");
    assert_eq!(video["original_filename"], "rust-introduction.mp4");
    assert_eq!(video["file_size"], 25_000);
}

#[sqlx::test]
async fn an_intent_with_invalid_fields_is_refused(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let long = "a".repeat(256);
    for (filename, mime_type, size, field) in [
        ("a.mp4", "image/png", 1, "mime_type"),
        ("a.mp4", "video/mp4; codecs=avc1", 1, "mime_type"),
        ("a.mp4", "", 1, "mime_type"),
        ("a.mp4", "video/mp4", 0, "file_size"),
        ("a.mp4", "video/mp4", -1, "file_size"),
        ("a.mp4", "video/mp4", MAX_BYTES + 1, "file_size"),
        ("  ", "video/mp4", 1, "filename"),
        ("../../other/original.mp4", "video/mp4", 1, "filename"),
        ("a\u{0}.mp4", "video/mp4", 1, "filename"),
        (&long, "video/mp4", 1, "filename"),
    ] {
        let answer = alice.intent(filename, mime_type, size).await;
        answer.assert_error(StatusCode::UNPROCESSABLE_ENTITY, "validation_failed");
        let fields = answer.json()["fields"].as_object().unwrap().clone();
        assert_eq!(
            fields.keys().collect::<Vec<_>>(),
            [field],
            "{filename:?} {mime_type:?}"
        );
    }
    assert_eq!(app.row_count().await, 0);
    assert_eq!(app.supabase.count("POST"), 0);
}

#[sqlx::test]
async fn an_intent_that_supabase_refuses_leaves_no_trace(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    for (status, code) in [
        (403, "AccessDenied"),
        (429, "SlowDown"),
        (500, "InternalError"),
    ] {
        app.supabase
            .fail("POST /object/upload/sign", 1, status, code);
        let answer = alice.intent("a.mp4", "video/mp4", 1).await;
        answer.assert_error(StatusCode::SERVICE_UNAVAILABLE, "storage_unavailable");
        assert!(!answer.text.contains(code), "the cause is for the log only");
    }
    assert!(app.log.text().contains("storage refused the credentials"));
    assert_eq!(app.row_count().await, 0);
}

// Completion

#[sqlx::test]
async fn completing_without_an_upload_is_refused(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let intent = alice.intent("a.mp4", "video/mp4", 10).await.json();
    let id = intent["video_id"].as_str().unwrap();

    alice
        .complete(id)
        .await
        .assert_error(StatusCode::CONFLICT, "upload_missing");

    assert_eq!(alice.show(id).await.json()["status"], "PENDING_UPLOAD");
    assert_eq!(app.process_all().await, 0);
}

#[sqlx::test]
async fn a_file_of_another_size_is_refused_and_can_be_uploaded_again(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let intent = alice.intent("a.mp4", "video/mp4", 10).await.json();
    let id = intent["video_id"].as_str().unwrap();
    put(&intent, vec![0; 11]).await;

    let answer = alice.complete(id).await;

    answer.assert_error(StatusCode::CONFLICT, "upload_size_mismatch");
    assert_eq!(alice.show(id).await.json()["status"], "PENDING_UPLOAD");
    assert_eq!(app.supabase.keys(), [""; 0]);

    assert_eq!(put(&intent, vec![0; 10]).await, StatusCode::OK);
    assert_eq!(alice.complete(id).await.json()["status"], "UPLOADED");
}

#[sqlx::test]
async fn a_storage_failure_during_completion_changes_nothing(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;
    app.supabase
        .fail("GET /object/info", 1, 404, "NoSuchBucket");

    let answer = alice.complete(&id).await;

    answer.assert_error(StatusCode::SERVICE_UNAVAILABLE, "storage_unavailable");
    assert_eq!(alice.complete(&id).await.json()["status"], "UPLOADED");
}

#[sqlx::test]
async fn completing_again_never_processes_again(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;

    let (first, second, third) = tokio::join!(
        alice.complete(&id),
        alice.complete(&id),
        alice.complete(&id)
    );
    for answer in [first, second, third] {
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        assert_eq!(answer.json()["status"], "UPLOADED");
    }
    // Two workers looking at the same time.
    let (one, other) = tokio::join!(app.process_all(), app.process_all());
    assert_eq!(one + other, 1);

    assert_eq!(alice.complete(&id).await.json()["status"], "READY");
    assert_eq!(app.process_all().await, 0);
    assert_eq!(
        app.supabase.count("POST /object/videos/"),
        1,
        "one thumbnail"
    );
}

// Processing

#[sqlx::test]
async fn a_valid_video_becomes_ready_with_its_metadata_and_a_thumbnail(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;

    let video = alice.process("video/mp4", mp4()).await;

    assert_eq!(video["status"], "READY", "{video}");
    assert_eq!(
        (&video["width"], &video["height"]),
        (&json!(320), &json!(180))
    );
    let duration = video["duration_seconds"].as_f64().unwrap();
    assert!((1.9..2.2).contains(&duration), "{duration}");
    assert_eq!(video["failure_reason"], Value::Null);
    let id = video["id"].as_str().unwrap();
    let key = format!("{}/{id}/thumbnail.jpg", alice.id);
    let image = app
        .supabase
        .object(&key)
        .expect("the thumbnail is in storage");
    assert!(image.starts_with(&[0xFF, 0xD8, 0xFF]), "a JPEG");
    let url = video["thumbnail_url"].as_str().unwrap();
    assert!(
        url.contains(&format!("/object/sign/videos/{key}?token=")),
        "{url}"
    );
}

#[sqlx::test]
async fn an_upright_phone_video_is_reported_as_displayed(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let folder = tempfile::tempdir().unwrap();
    let flat = folder.path().join("flat.mp4");
    std::fs::write(&flat, mp4()).unwrap();
    let flat = flat.to_str().unwrap();
    let upright = generate(
        "mov",
        &["-display_rotation", "90", "-i", flat, "-c", "copy"],
    );

    let video = alice.process("video/quicktime", upright).await;

    assert_eq!(video["status"], "READY", "{video}");
    assert_eq!(
        (&video["width"], &video["height"]),
        (&json!(180), &json!(320))
    );
}

#[sqlx::test]
async fn webm_is_supported(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let codec = ["-c:v", "libvpx", "-deadline", "realtime"];

    let webm = generate("webm", &[&PICTURE[..], &codec].concat());

    let video = alice.process("video/webm", webm).await;
    assert_eq!(video["status"], "READY", "{video}");
}

#[sqlx::test]
async fn files_that_are_not_the_announced_video_fail_with_a_reason(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    // A playlist: some versions of FFmpeg would fetch the address in it.
    let playlist = b"#EXTM3U\n#EXTINF:1,\nhttp://127.0.0.1:1/x.ts\n#EXT-X-ENDLIST\n".to_vec();
    let mut damaged = mp4();
    damaged.truncate(200);
    let picture = generate("png", &[&PICTURE[..], &["-frames:v", "1"]].concat());
    let avi = generate("avi", &PICTURE);
    let sound = generate("mp4", &SOUND);

    for (content, mime_type, reason) in [
        (b"not a video".to_vec(), "video/mp4", "not a video"),
        (playlist, "video/mp4", "not a video"),
        (damaged, "video/mp4", "not a video"),
        (picture, "video/mp4", "not a video"),
        (avi, "video/mp4", "not a video"),
        (sound, "video/mp4", "no video in it"),
        (mp4(), "video/webm", "uploaded as WebM"),
    ] {
        let video = alice.process(mime_type, content).await;
        assert_failed(&video, reason);
    }
    assert!(
        app.supabase
            .keys()
            .iter()
            .all(|key| key.contains("/original."))
    );
}

#[sqlx::test]
async fn a_video_over_the_duration_limit_fails(pool: PgPool) {
    let mut app = App::new(&pool).await;
    app.config.max_duration = Duration::from_secs(1);
    let alice = app.user("alice@example.com").await;

    let video = alice.process("video/mp4", mp4()).await;

    assert_failed(&video, "The limit is 1 seconds");
}

#[sqlx::test]
async fn a_passing_storage_failure_does_not_fail_the_video(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    app.supabase
        .fail("GET /object/authenticated", 1, 429, "SlowDown");
    app.supabase
        .fail("POST /object/videos/", 1, 503, "InternalError");

    let video = alice.process("video/mp4", mp4()).await;

    assert_eq!(video["status"], "READY", "{video}");
}

#[sqlx::test]
async fn a_lasting_failure_on_our_side_fails_the_video_without_details(pool: PgPool) {
    let mut app = App::new(&pool).await;
    app.supabase
        .fail("POST /object/videos/", 1, 403, "AccessDenied");
    let video = {
        let alice = app.user("alice@example.com").await;
        alice.process("video/mp4", mp4()).await
    };
    assert_failed(&video, "on our side");

    app.config.ffprobe = "no-such-program".into();
    let bob = app.user("bob@example.com").await;
    let video = bob.process("video/mp4", mp4()).await;
    assert_failed(&video, "on our side");
    assert!(!video.to_string().contains("no-such-program"));
    assert!(app.log.text().contains("no-such-program"));
}

#[sqlx::test]
async fn processing_stops_at_its_timeout(pool: PgPool) {
    let mut app = App::new(&pool).await;
    app.config.processing_timeout = Duration::from_millis(300);
    let alice = app.user("alice@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;
    alice.complete(&id).await;
    app.supabase.answer_after(Duration::from_secs(5));

    let started = std::time::Instant::now();
    app.process_all().await;

    assert!(started.elapsed() < Duration::from_secs(4));
    app.supabase.answer_after(Duration::ZERO);
    assert_failed(&alice.show(&id).await.json(), "too long");
}

#[sqlx::test]
async fn the_worker_starts_on_completion_and_requeues_on_shutdown(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let worker = tokio::spawn(app.processor().run(async {
        let _ = stopped.await;
    }));
    let status_becomes = async |id: &str, wanted: &str| {
        for _ in 0..200 {
            if alice.show(id).await.json()["status"] == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the video did not become {wanted}");
    };

    let first = alice.upload("video/mp4", mp4()).await;
    alice.complete(&first).await;
    status_becomes(&first, "READY").await;

    let second = alice.upload("video/mp4", mp4()).await;
    alice.complete(&second).await;
    app.supabase.answer_after(Duration::from_secs(1));
    status_becomes(&second, "PROCESSING").await;
    drop(stop);
    worker.await.unwrap();
    app.supabase.answer_after(Duration::ZERO);
    assert_eq!(alice.show(&second).await.json()["status"], "UPLOADED");
    assert_eq!(app.process_all().await, 1);
    assert_eq!(alice.show(&second).await.json()["status"], "READY");
}

#[sqlx::test]
async fn a_video_whose_worker_died_fails_instead_of_hanging(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;
    alice.complete(&id).await;
    app.processor()
        .claim()
        .await
        .expect("claimed, then never finished");

    app.processor().clean_up().await;
    assert_eq!(
        alice.show(&id).await.json()["status"],
        "PROCESSING",
        "may be alive"
    );

    sqlx::query("UPDATE videos SET updated_at = now() - interval '3 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    app.processor().clean_up().await;
    assert_failed(&alice.show(&id).await.json(), "interrupted");
}

// Listing

#[sqlx::test]
async fn the_list_is_paginated_newest_first(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    for name in ["1.mp4", "2.mp4", "3.mp4"] {
        alice.intent(name, "video/mp4", 1).await;
    }
    let names = async |query: &str| {
        let page = alice
            .call(Method::GET, &format!("/api/v1/videos{query}"))
            .await
            .json();
        assert_eq!(page["total"], 3);
        let videos = page["videos"].as_array().unwrap().iter();
        videos
            .map(|video| video["original_filename"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    assert_eq!(names("").await, ["3.mp4", "2.mp4", "1.mp4"]);
    assert_eq!(names("?limit=2").await, ["3.mp4", "2.mp4"]);
    assert_eq!(names("?limit=2&offset=2").await, ["1.mp4"]);
    assert_eq!(names("?limit=1000000").await.len(), 3);
    let invalid = alice.call(Method::GET, "/api/v1/videos?limit=-1").await;
    invalid.assert_error(StatusCode::BAD_REQUEST, "invalid_query");
}

#[sqlx::test]
async fn videos_are_listed_even_when_thumbnails_cannot_be_signed(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    alice.process("video/mp4", mp4()).await;
    app.supabase
        .fail("POST /object/sign/", 1, 500, "InternalError");

    let page = alice.call(Method::GET, "/api/v1/videos").await;

    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.json()["videos"][0]["status"], "READY");
    assert_eq!(page.json()["videos"][0]["thumbnail_url"], Value::Null);
}

// Ownership

#[sqlx::test]
async fn another_users_video_does_not_exist(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let bob = app.user("bob@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;

    for answer in [
        bob.show(&id).await,
        bob.complete(&id).await,
        bob.delete(&id).await,
    ] {
        answer.assert_error(StatusCode::NOT_FOUND, "video_not_found");
    }
    let missing = bob.show(&Uuid::new_v4().to_string()).await;
    assert_eq!(missing.text, bob.show(&id).await.text, "indistinguishable");
    bob.show("not-a-uuid")
        .await
        .assert_error(StatusCode::NOT_FOUND, "video_not_found");
    assert_eq!(
        bob.call(Method::GET, "/api/v1/videos").await.json()["total"],
        0
    );

    assert_eq!(app.supabase.keys().len(), 1, "the file is still there");
    let video = alice.show(&id).await.json();
    assert_eq!(
        (&video["status"], &video["deleting"]),
        (&json!("PENDING_UPLOAD"), &json!(false))
    );
}

// Deletion

#[sqlx::test]
async fn deleting_removes_the_files_and_the_row(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let kept = alice.process("video/mp4", mp4()).await;
    let video = alice.process("video/mp4", mp4()).await;
    let id = video["id"].as_str().unwrap();
    assert_eq!(app.supabase.keys().len(), 4);

    let answer = alice.delete(id).await;

    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    alice
        .show(id)
        .await
        .assert_error(StatusCode::NOT_FOUND, "video_not_found");
    alice
        .delete(id)
        .await
        .assert_error(StatusCode::NOT_FOUND, "video_not_found");
    let kept = kept["id"].as_str().unwrap();
    assert_eq!(app.supabase.keys().len(), 2);
    assert!(app.supabase.keys().iter().all(|key| key.contains(kept)));
}

#[sqlx::test]
async fn a_deletion_that_storage_refuses_stays_visible_and_is_finished_later(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let video = alice.process("video/mp4", mp4()).await;
    let id = video["id"].as_str().unwrap();
    app.supabase
        .fail("DELETE /object/videos", 2, 500, "InternalError");

    let answer = alice.delete(id).await;

    assert_eq!(answer.status, StatusCode::ACCEPTED, "{}", answer.text);
    assert_eq!(answer.json()["deleting"], true);
    assert_eq!(alice.show(id).await.json()["deleting"], true);
    assert_eq!(app.supabase.keys().len(), 2, "nothing was deleted");

    app.processor().clean_up().await;
    assert_eq!(alice.show(id).await.status, StatusCode::OK, "failed again");
    app.processor().clean_up().await;
    alice
        .show(id)
        .await
        .assert_error(StatusCode::NOT_FOUND, "video_not_found");
    assert_eq!(app.supabase.keys(), [""; 0]);
}

#[sqlx::test]
async fn a_video_being_deleted_is_not_processed(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;
    alice.complete(&id).await;
    app.supabase
        .fail("DELETE /object/videos", 1, 500, "InternalError");
    alice.delete(&id).await;

    assert_eq!(app.process_all().await, 0);
    alice
        .complete(&id)
        .await
        .assert_error(StatusCode::NOT_FOUND, "video_not_found");
}

#[sqlx::test]
async fn deleting_during_processing_leaves_no_thumbnail_behind(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;
    alice.complete(&id).await;
    let processor = app.processor();
    let claimed = processor.claim().await.unwrap();
    // Storage fails, so the original is still there and processing gets to the end.
    app.supabase
        .fail("DELETE /object/videos", 1, 500, "InternalError");
    assert_eq!(alice.delete(&id).await.status, StatusCode::ACCEPTED);

    processor.process(&claimed).await;

    assert_eq!(
        app.supabase.count("POST /object/videos/"),
        1,
        "it was uploaded"
    );
    assert!(
        !app.supabase
            .keys()
            .iter()
            .any(|key| key.contains("thumbnail"))
    );
    assert_eq!(
        alice.show(&id).await.json()["status"],
        "PROCESSING",
        "never READY"
    );
    processor.clean_up().await;
    assert_eq!(app.row_count().await, 0);
}

// The database refuses what the code must never do.

#[sqlx::test]
async fn the_schema_refuses_inconsistent_videos(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let id = alice.upload("video/mp4", mp4()).await;
    for update in [
        "UPDATE videos SET status = 'READY'",
        "UPDATE videos SET status = 'FAILED'",
        "UPDATE videos SET status = 'DONE'",
        "UPDATE videos SET storage_key = 'someone-else/video/original.mp4'",
        "UPDATE videos SET user_id = gen_random_uuid()",
        "DELETE FROM users",
    ] {
        assert!(
            sqlx::query(update).execute(&pool).await.is_err(),
            "{update}"
        );
    }
    assert_eq!(alice.show(&id).await.json()["status"], "PENDING_UPLOAD");
}

// Leaks

#[sqlx::test]
async fn keys_and_signed_urls_are_never_logged_even_at_trace_level(pool: PgPool) {
    let app = App::new(&pool).await;
    let alice = app.user("alice@example.com").await;
    let video = alice.process("video/mp4", mp4()).await;
    alice.call(Method::GET, "/api/v1/videos").await;
    app.supabase
        .fail("DELETE /object/videos", 1, 403, "AccessDenied");
    alice.delete(video["id"].as_str().unwrap()).await;

    let log = app.log.text();
    assert!(log.contains("video processed"), "{log}");
    for secret in [SERVICE_KEY, TOKEN_CANARY] {
        assert!(!log.contains(secret), "{secret:?} was logged");
    }
}
