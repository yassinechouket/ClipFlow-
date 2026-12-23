//! Object storage for videos and thumbnails.
//!
//! The rest of the application sees [`Storage`] and speaks of keys, authorizations and
//! [`StorageError`]s. That the objects are in Supabase, and what its API looks like, is known
//! to `supabase.rs` only.

#[cfg(test)]
pub mod fake;
mod supabase;

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use thiserror::Error;

pub use supabase::Storage;

/// Permission to upload one object, once, without any other credentials. Has no `Debug`: the
/// URL is a secret.
pub struct UploadAuthorization {
    pub method: &'static str,
    pub url: String,
    pub headers: BTreeMap<&'static str, String>,
    pub expires_at: DateTime<Utc>,
}

/// What storage itself knows about an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectInfo {
    pub size: i64,
}

/// Never contains a key, a signed URL or a response body, so it can be logged.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("the object does not exist in storage")]
    ObjectNotFound,
    #[error("an object with this key already exists in storage")]
    AlreadyExists,
    #[error("the storage bucket does not exist")]
    BucketNotFound,
    #[error("the storage bucket is public, it must be private")]
    BucketIsPublic,
    #[error("storage refused the credentials or the permission")]
    Denied,
    #[error("storage is limiting the request rate")]
    RateLimited,
    #[error("the object is larger than expected")]
    TooLarge,
    #[error("could not reach storage: {0}")]
    Network(#[source] reqwest::Error),
    #[error("unexpected answer from storage: status {status}, code {code:?}")]
    Unexpected { status: u16, code: Option<String> },
    #[error("could not write the downloaded object: {0}")]
    LocalFile(#[from] std::io::Error),
}

impl StorageError {
    /// Whether the same request can succeed a moment later.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Network(_) | Self::RateLimited => true,
            Self::Unexpected { status, .. } => *status >= 500,
            _ => false,
        }
    }
}
