//! Client for the Supabase Storage REST API.
//!
//! Checked against the server's source (github.com/supabase/storage, `src/http/routes/object`)
//! and the official JavaScript client. Two things to know when changing it:
//!
//! - Most errors arrive as HTTP 400. The real status is in the JSON body, as a string:
//!   `{"statusCode": "404", "code": "NoSuchKey", "error": "not_found", "message": "..."}`.
//! - Whether an upload may overwrite is fixed when its URL is signed. An `x-upsert` header on
//!   the upload itself does nothing.

use std::{collections::BTreeMap, path::Path, time::Duration};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use reqwest::{
    Client, Method, RequestBuilder, Response, StatusCode,
    header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use serde::Deserialize;
use serde_json::json;
use tokio::{fs::File, io::AsyncWriteExt};

use super::{ObjectInfo, StorageError, UploadAuthorization};
use crate::config::StorageConfig;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// For requests that carry no file. Transfers are limited by their caller instead.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// A transfer that receives nothing for this long is dead.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

const API_KEY: HeaderName = HeaderName::from_static("apikey");

/// Cheap to clone: clones share the connections.
#[derive(Clone)]
pub struct Storage {
    http: Client,
    /// `https://<project>.supabase.co/storage/v1`
    base_url: String,
    bucket: String,
}

#[derive(Deserialize)]
struct Bucket {
    public: bool,
}

#[derive(Deserialize)]
struct SignedUpload {
    /// Relative to the base URL, with the token in the query.
    url: String,
    token: String,
}

/// The part of the token's payload that says when it stops working.
#[derive(Deserialize)]
struct TokenPayload {
    exp: i64,
}

#[derive(Deserialize)]
struct SignedDownload {
    path: Option<String>,
    /// Null for an object that does not exist.
    #[serde(rename = "signedURL")]
    signed_url: Option<String>,
}

#[derive(Deserialize)]
struct Info {
    size: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ErrorBody {
    #[serde(rename = "statusCode")]
    status_code: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

impl Storage {
    pub fn new(config: &StorageConfig) -> Result<Self, StorageError> {
        Ok(Self {
            http: Client::builder()
                .default_headers(credentials(&config.service_role_key)?)
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT)
                // A redirect would take the credentials somewhere else.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(network)?,
            base_url: format!("{}/storage/v1", config.supabase_url),
            bucket: config.bucket.clone(),
        })
    }

    /// Proves that the credentials work and that nobody can read the bucket without them.
    pub async fn check_bucket(&self) -> Result<(), StorageError> {
        let request = self.request(Method::GET, &format!("bucket/{}", self.bucket));
        let bucket: Bucket = read_json(send(request.timeout(REQUEST_TIMEOUT)).await?).await?;
        if bucket.public {
            return Err(StorageError::BucketIsPublic);
        }
        Ok(())
    }

    /// Lets whoever holds the result upload one object under `key`. It cannot replace an
    /// object that exists. Supabase decides how long it is valid: two hours.
    pub async fn authorize_upload(
        &self,
        key: &str,
        content_type: &str,
    ) -> Result<UploadAuthorization, StorageError> {
        let path = format!("object/upload/sign/{}/{key}", self.bucket);
        let request = self.request(Method::POST, &path).json(&json!({}));
        let response = send(request.timeout(REQUEST_TIMEOUT)).await?;
        let status = response.status();
        let signed: SignedUpload = read_json(response).await?;
        let expires_at = token_expiry(&signed.token).ok_or_else(|| unexpected(status))?;
        Ok(UploadAuthorization {
            method: "PUT",
            url: self.absolute(&signed.url, status)?,
            headers: BTreeMap::from([("content-type", content_type.to_owned())]),
            expires_at,
        })
    }

    pub async fn object_info(&self, key: &str) -> Result<ObjectInfo, StorageError> {
        let request = self.request(Method::GET, &format!("object/info/{}/{key}", self.bucket));
        let response = send(request.timeout(REQUEST_TIMEOUT)).await?;
        let status = response.status();
        let info: Info = read_json(response).await?;
        let size = info.size.ok_or_else(|| unexpected(status))?;
        Ok(ObjectInfo { size })
    }

    /// Writes the object to a new local file. Stops as soon as it exceeds `max_bytes`. The
    /// caller limits the time.
    pub async fn download(&self, key: &str, to: &Path, max_bytes: i64) -> Result<(), StorageError> {
        let path = format!("object/authenticated/{}/{key}", self.bucket);
        let mut response = send(self.request(Method::GET, &path)).await?;
        let mut file = File::create(to).await?;
        let mut remaining = max_bytes;
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            remaining -= i64::try_from(chunk.len()).unwrap_or(i64::MAX);
            if remaining < 0 {
                return Err(StorageError::TooLarge);
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        Ok(())
    }

    /// Stores a new object. Fails with `AlreadyExists` rather than replace one. The caller
    /// limits the time.
    pub async fn upload(
        &self,
        key: &str,
        content_type: &'static str,
        content: Vec<u8>,
    ) -> Result<(), StorageError> {
        let request = self
            .request(Method::POST, &format!("object/{}/{key}", self.bucket))
            .header(CONTENT_TYPE, content_type)
            .header(CACHE_CONTROL, "max-age=3600")
            .body(content);
        send(request).await.map(|_| ())
    }

    /// Succeeds when none of the objects exists afterwards, whether or not they did before.
    pub async fn delete(&self, keys: &[String]) -> Result<(), StorageError> {
        let request = self
            .request(Method::DELETE, &format!("object/{}", self.bucket))
            .json(&json!({ "prefixes": keys }));
        send(request.timeout(REQUEST_TIMEOUT)).await.map(|_| ())
    }

    /// Temporary links by key. An object that does not exist is left out.
    pub async fn signed_download_urls(
        &self,
        keys: &[&str],
        valid_for: Duration,
    ) -> Result<BTreeMap<String, String>, StorageError> {
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let request = self
            .request(Method::POST, &format!("object/sign/{}", self.bucket))
            .json(&json!({ "expiresIn": valid_for.as_secs(), "paths": keys }));
        let response = send(request.timeout(REQUEST_TIMEOUT)).await?;
        let status = response.status();
        let signed: Vec<SignedDownload> = read_json(response).await?;
        signed
            .into_iter()
            .filter_map(|item| Some((item.path?, item.signed_url?)))
            .map(|(key, url)| Ok((key, self.absolute(&url, status)?)))
            .collect()
    }

    /// Keys and the bucket name consist of characters that need no encoding.
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}/{path}", self.base_url))
    }

    fn absolute(&self, url: &str, status: StatusCode) -> Result<String, StorageError> {
        if url.starts_with("/object/") {
            Ok(format!("{}{url}", self.base_url))
        } else {
            Err(unexpected(status))
        }
    }
}

/// A secret key (`sb_secret_...`) goes into `apikey` only: Supabase tries to parse whatever
/// is in `Authorization` as a JWT. The legacy `service_role` key is one, and is needed there.
fn credentials(key: &str) -> Result<HeaderMap, StorageError> {
    let secret = |value: String| {
        let mut value = HeaderValue::try_from(value).map_err(|_| StorageError::Denied)?;
        // Keeps the value out of the HTTP library's own logs.
        value.set_sensitive(true);
        Ok::<_, StorageError>(value)
    };
    let mut headers = HeaderMap::from_iter([(API_KEY, secret(key.to_owned())?)]);
    if !key.starts_with("sb_") {
        headers.insert(AUTHORIZATION, secret(format!("Bearer {key}"))?);
    }
    Ok(headers)
}

async fn send(request: RequestBuilder) -> Result<Response, StorageError> {
    let response = request.send().await.map_err(network)?;
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let body = response.json().await.unwrap_or_default();
    Err(classify(status, body))
}

async fn read_json<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, StorageError> {
    let status = response.status();
    response.json().await.map_err(|err| {
        if err.is_decode() {
            unexpected(status)
        } else {
            network(err)
        }
    })
}

fn classify(http_status: StatusCode, body: ErrorBody) -> StorageError {
    let status = body
        .status_code
        .and_then(|status| status.parse().ok())
        .unwrap_or(http_status.as_u16());
    // Older servers send only `error`, with other words for the same things.
    let code = body.code.or(body.error);
    match (status, code.as_deref()) {
        (_, Some("NoSuchBucket" | "Bucket not found")) => StorageError::BucketNotFound,
        (_, Some("NoSuchKey" | "not_found")) => StorageError::ObjectNotFound,
        (_, Some("SlowDown")) | (429, _) => StorageError::RateLimited,
        (_, Some("InvalidJWT" | "ExpiredToken")) | (401 | 403, _) => StorageError::Denied,
        (409, _) => StorageError::AlreadyExists,
        (413, _) => StorageError::TooLarge,
        _ => StorageError::Unexpected { status, code },
    }
}

fn unexpected(status: StatusCode) -> StorageError {
    StorageError::Unexpected {
        status: status.as_u16(),
        code: None,
    }
}

fn network(err: reqwest::Error) -> StorageError {
    StorageError::Network(err.without_url())
}

/// Reads the token without checking its signature: it came from Supabase just now, and the
/// expiry is passed on for information only.
fn token_expiry(token: &str) -> Option<DateTime<Utc>> {
    let payload = token.split('.').nth(1)?;
    let payload = BASE64_URL_SAFE_NO_PAD.decode(payload).ok()?;
    let payload: TokenPayload = serde_json::from_slice(&payload).ok()?;
    DateTime::from_timestamp(payload.exp, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::fake::{FakeSupabase, SERVICE_KEY};

    const KEY: &str = "user/video/original.mp4";

    fn classified(http: u16, body: serde_json::Value) -> StorageError {
        let body = serde_json::from_value(body).unwrap();
        classify(StatusCode::from_u16(http).unwrap(), body)
    }

    /// Bodies recorded from supabase/storage-api v1.112.35.
    #[test]
    fn errors_are_recognized_by_the_body_not_the_http_status() {
        let missing = classified(
            400,
            json!({"statusCode":"404","error":"not_found","message":"Object not found","code":"NoSuchKey"}),
        );
        assert!(matches!(missing, StorageError::ObjectNotFound), "{missing}");
        // Must not look like a missing object: every upload would seem not to have arrived.
        let no_bucket = classified(
            400,
            json!({"statusCode":"404","error":"Bucket not found","message":"Bucket not found","code":"NoSuchBucket"}),
        );
        assert!(
            matches!(no_bucket, StorageError::BucketNotFound),
            "{no_bucket}"
        );
        let bad_key = classified(
            400,
            json!({"statusCode":"403","error":"Unauthorized","message":"Invalid Compact JWS","code":"AccessDenied"}),
        );
        assert!(matches!(bad_key, StorageError::Denied), "{bad_key}");
        let duplicate = classified(
            400,
            json!({"statusCode":"409","error":"Duplicate","message":"The resource already exists","code":"KeyAlreadyExists"}),
        );
        assert!(
            matches!(duplicate, StorageError::AlreadyExists),
            "{duplicate}"
        );
        let expired = classified(
            400,
            json!({"statusCode":"400","error":"InvalidJWT","code":"InvalidJWT"}),
        );
        assert!(matches!(expired, StorageError::Denied), "{expired}");
    }

    #[test]
    fn only_failures_that_can_pass_are_temporary() {
        let gateway = classified(502, json!({}));
        let limited = classified(429, json!({"statusCode":"429","code":"SlowDown"}));
        assert!(matches!(limited, StorageError::RateLimited), "{limited}");
        assert!(gateway.is_temporary() && limited.is_temporary());
        assert!(!classified(401, json!({})).is_temporary());
        assert!(!classified(400, json!({"code":"InvalidRequest"})).is_temporary());
    }

    #[tokio::test]
    async fn a_secret_key_is_never_sent_as_a_bearer_token() {
        let fake = FakeSupabase::start().await;
        fake.storage().check_bucket().await.unwrap();
        assert_eq!(fake.last_headers()["apikey"], SERVICE_KEY);
        assert!(!fake.last_headers().contains_key(AUTHORIZATION));

        fake.storage_with_key("eyJ.legacy.jwt")
            .check_bucket()
            .await
            .unwrap();
        assert_eq!(fake.last_headers()["apikey"], "eyJ.legacy.jwt");
        assert_eq!(fake.last_headers()[AUTHORIZATION], "Bearer eyJ.legacy.jwt");
    }

    #[tokio::test]
    async fn a_public_bucket_is_refused() {
        let fake = FakeSupabase::start().await;
        fake.make_public();
        let err = fake.storage().check_bucket().await.unwrap_err();
        assert!(matches!(err, StorageError::BucketIsPublic), "{err}");
    }

    #[tokio::test]
    async fn a_download_stops_at_the_expected_size() {
        let fake = FakeSupabase::start().await;
        fake.put(KEY, vec![7; 1000]);
        let folder = tempfile::tempdir().unwrap();

        let exact = folder.path().join("exact");
        fake.storage().download(KEY, &exact, 1000).await.unwrap();
        assert_eq!(std::fs::read(exact).unwrap(), vec![7; 1000]);

        let short = folder.path().join("short");
        let err = fake.storage().download(KEY, &short, 999).await.unwrap_err();
        assert!(matches!(err, StorageError::TooLarge), "{err}");
    }

    #[tokio::test]
    async fn a_connection_failure_does_not_reveal_the_url() {
        let storage = Storage::new(&StorageConfig::unreachable()).unwrap();
        let err = storage.object_info("secret-path").await.unwrap_err();
        assert!(err.is_temporary());
        assert!(!format!("{err} {err:?}").contains("secret-path"), "{err:?}");
    }

    /// Runs every operation against the Supabase project in `.env`:
    /// `cargo test real_supabase -- --ignored`. Removes what it creates.
    #[tokio::test]
    #[ignore = "needs a real Supabase project"]
    async fn the_real_supabase_behaves_as_this_client_expects() {
        crate::config::load_dotenv().unwrap();
        let storage = Storage::new(&crate::config::Config::from_env().unwrap().storage).unwrap();
        storage.check_bucket().await.unwrap();
        let folder = format!("contract-test/{}", uuid::Uuid::new_v4());
        let (original, thumbnail) = (format!("{folder}/original.mp4"), format!("{folder}/t.jpg"));

        let missing = storage.object_info(&original).await.unwrap_err();
        assert!(matches!(missing, StorageError::ObjectNotFound), "{missing}");

        let upload = storage
            .authorize_upload(&original, "video/mp4")
            .await
            .unwrap();
        assert!(upload.expires_at > Utc::now());
        let put = async |url: &str, content: &'static str| {
            let mut request = Client::new().request(upload.method.parse().unwrap(), url);
            for (name, value) in &upload.headers {
                request = request.header(*name, value);
            }
            request.body(content).send().await.unwrap().status()
        };
        let elsewhere = upload.url.replace("original.mp4", "other.mp4");
        assert!(
            !put(&elsewhere, "content").await.is_success(),
            "one path only"
        );
        assert!(put(&upload.url, "content").await.is_success());
        assert!(
            !put(&upload.url, "replaced").await.is_success(),
            "once only"
        );
        assert_eq!(storage.object_info(&original).await.unwrap().size, 7);

        storage
            .upload(&thumbnail, "image/jpeg", vec![1, 2])
            .await
            .unwrap();
        let again = storage
            .upload(&thumbnail, "image/jpeg", vec![3])
            .await
            .unwrap_err();
        assert!(matches!(again, StorageError::AlreadyExists), "{again}");

        let local = tempfile::tempdir().unwrap();
        let file = local.path().join("original");
        storage.download(&original, &file, 7).await.unwrap();
        assert_eq!(std::fs::read(file).unwrap(), b"content");

        let absent = format!("{folder}/absent");
        let urls = storage
            .signed_download_urls(&[&thumbnail, &absent], Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(urls.keys().collect::<Vec<_>>(), [&thumbnail]);
        let image = reqwest::get(&urls[&thumbnail])
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(image, vec![1, 2]);

        let keys = [original.clone(), thumbnail];
        storage.delete(&keys).await.unwrap();
        storage.delete(&keys).await.expect("deleting twice is fine");
        let gone = storage.object_info(&original).await.unwrap_err();
        assert!(matches!(gone, StorageError::ObjectNotFound), "{gone}");
    }
}
