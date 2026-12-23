//! A stand-in for Supabase Storage: keeps objects in memory and answers over HTTP the way the
//! real server does. The answers were recorded from supabase/storage-api v1.112.35.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Bytes, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};

use super::Storage;
use crate::config::StorageConfig;

pub const SERVICE_KEY: &str = "sb_secret_canary-service-key";
pub const TOKEN_CANARY: &str = "canary-signature";

#[derive(Clone)]
pub struct FakeSupabase {
    url: String,
    state: Arc<Mutex<Fake>>,
}

#[derive(Default)]
struct Fake {
    public: bool,
    objects: BTreeMap<String, Bytes>,
    failures: Vec<Failure>,
    delay: Duration,
    requests: Vec<(String, HeaderMap)>,
}

struct Failure {
    request: String,
    times: usize,
    status: u16,
    code: &'static str,
}

impl FakeSupabase {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(Fake::default()));
        let app = Router::new().fallback(answer).with_state(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, state }
    }

    pub fn storage(&self) -> Storage {
        self.storage_with_key(SERVICE_KEY)
    }

    pub fn storage_with_key(&self, key: &str) -> Storage {
        Storage::new(&StorageConfig {
            supabase_url: self.url.clone(),
            service_role_key: key.to_owned(),
            bucket: "videos".to_owned(),
        })
        .unwrap()
    }

    /// Makes the next `times` requests fail whose `METHOD /path` starts with `request`.
    pub fn fail(&self, request: &str, times: usize, status: u16, code: &'static str) {
        self.state.lock().unwrap().failures.push(Failure {
            request: request.to_owned(),
            times,
            status,
            code,
        });
    }

    pub fn make_public(&self) {
        self.state.lock().unwrap().public = true;
    }

    pub fn answer_after(&self, delay: Duration) {
        self.state.lock().unwrap().delay = delay;
    }

    pub fn object(&self, key: &str) -> Option<Bytes> {
        self.state.lock().unwrap().objects.get(key).cloned()
    }

    pub fn keys(&self) -> Vec<String> {
        self.state.lock().unwrap().objects.keys().cloned().collect()
    }

    pub fn put(&self, key: &str, content: impl Into<Bytes>) {
        let mut fake = self.state.lock().unwrap();
        fake.objects.insert(key.to_owned(), content.into());
    }

    /// How many requests so far started with this `METHOD /path`.
    pub fn count(&self, request: &str) -> usize {
        let fake = self.state.lock().unwrap();
        let matching = fake.requests.iter().filter(|(r, _)| r.starts_with(request));
        matching.count()
    }

    pub fn last_headers(&self) -> HeaderMap {
        self.state
            .lock()
            .unwrap()
            .requests
            .last()
            .unwrap()
            .1
            .clone()
    }
}

/// Errors are HTTP 400 with the real status inside, except for a few that are not.
fn error(status: u16, code: &str) -> Response {
    let http = match status {
        429 | 500.. => StatusCode::from_u16(status).unwrap(),
        _ => StatusCode::BAD_REQUEST,
    };
    let body =
        json!({ "statusCode": status.to_string(), "code": code, "error": code, "message": "m" });
    (http, Json(body)).into_response()
}

async fn answer(State(state): State<Arc<Mutex<Fake>>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, usize::MAX).await.unwrap();
    let path = parts.uri.path().strip_prefix("/storage/v1").unwrap();
    let line = format!("{} {path}", parts.method);
    let delay = {
        let mut fake = state.lock().unwrap();
        fake.requests.push((line.clone(), parts.headers.clone()));
        fake.delay
    };
    tokio::time::sleep(delay).await;

    let mut fake = state.lock().unwrap();
    if let Some(failure) = fake
        .failures
        .iter_mut()
        .find(|failure| failure.times > 0 && line.starts_with(&failure.request))
    {
        failure.times -= 1;
        return error(failure.status, failure.code);
    }
    let json_body = || serde_json::from_slice::<Value>(&body).unwrap();
    let strings = |value: &Value| -> Vec<String> {
        let items = value.as_array().unwrap().iter();
        items
            .map(|item| item.as_str().unwrap().to_owned())
            .collect()
    };

    if line == "GET /bucket/videos" {
        return Json(json!({ "id": "videos", "public": fake.public })).into_response();
    }
    if let Some(key) = path.strip_prefix("/object/upload/sign/videos/") {
        if parts.method == Method::PUT {
            let allowed = parts.uri.query().unwrap_or_default().contains(TOKEN_CANARY);
            return if !allowed {
                error(400, "InvalidJWT")
            } else if fake.objects.contains_key(key) {
                error(409, "KeyAlreadyExists")
            } else {
                fake.objects.insert(key.to_owned(), body);
                Json(json!({ "Key": key })).into_response()
            };
        }
        let expiry = chrono::Utc::now().timestamp() + 7200;
        let payload = json!({ "url": key, "upsert": false, "exp": expiry }).to_string();
        let token = format!(
            "e30.{}.{TOKEN_CANARY}",
            BASE64_URL_SAFE_NO_PAD.encode(payload)
        );
        let url = format!("/object/upload/sign/videos/{key}?token={token}");
        return Json(json!({ "url": url, "token": token })).into_response();
    }
    if let Some(key) = path.strip_prefix("/object/info/videos/") {
        return match fake.objects.get(key) {
            Some(object) => Json(json!({ "name": key, "size": object.len() })).into_response(),
            None => error(404, "NoSuchKey"),
        };
    }
    if let Some(key) = path.strip_prefix("/object/authenticated/videos/") {
        return match fake.objects.get(key) {
            Some(object) => ([(header::CONTENT_TYPE, "video/mp4")], object.clone()).into_response(),
            None => error(404, "NoSuchKey"),
        };
    }
    if line == "POST /object/sign/videos" {
        let signed = strings(&json_body()["paths"]).into_iter().map(|key| {
            let url = fake
                .objects
                .contains_key(&key)
                .then(|| format!("/object/sign/videos/{key}?token={TOKEN_CANARY}"));
            json!({ "error": null, "path": key, "signedURL": url })
        });
        return Json(signed.collect::<Vec<_>>()).into_response();
    }
    if line == "DELETE /object/videos" {
        for key in strings(&json_body()["prefixes"]) {
            fake.objects.remove(&key);
        }
        return Json(json!([])).into_response();
    }
    if let Some(key) = line.strip_prefix("POST /object/videos/") {
        if fake.objects.contains_key(key) {
            return error(409, "KeyAlreadyExists");
        }
        fake.objects.insert(key.to_owned(), body);
        return Json(json!({ "Key": key })).into_response();
    }
    panic!("the fake does not know {line}");
}
