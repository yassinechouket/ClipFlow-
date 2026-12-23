use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    domain::{Video, VideoFormat, VideoStatus},
    error::FieldErrors,
    storage::UploadAuthorization,
};

const MAX_FILENAME_CHARS: usize = 255;
const MAX_PAGE_SIZE: u32 = 100;

#[derive(Deserialize)]
pub struct UploadIntentRequest {
    filename: String,
    mime_type: String,
    file_size: i64,
}

/// An [`UploadIntentRequest`] that passed validation. Still only what the browser claims.
pub struct UploadIntent {
    pub filename: String,
    pub format: VideoFormat,
    pub file_size: i64,
}

impl UploadIntentRequest {
    pub fn validate(self, max_upload_bytes: i64) -> Result<UploadIntent, FieldErrors> {
        let mut errors = FieldErrors::new();
        let filename = self.filename.trim();
        // Only ever displayed, but a path or a control character is never a file's name.
        if filename.is_empty()
            || filename.chars().count() > MAX_FILENAME_CHARS
            || filename.contains(|c: char| c.is_control() || matches!(c, '/' | '\\'))
        {
            errors.insert(
                "filename",
                format!("must be a file name of 1 to {MAX_FILENAME_CHARS} characters"),
            );
        }
        if self.file_size <= 0 {
            errors.insert("file_size", "must be more than 0 bytes".to_owned());
        } else if self.file_size > max_upload_bytes {
            errors.insert(
                "file_size",
                format!("must be at most {max_upload_bytes} bytes"),
            );
        }
        let format = VideoFormat::from_mime_type(&self.mime_type);
        if format.is_none() {
            errors.insert(
                "mime_type",
                "must be video/mp4, video/quicktime or video/webm".to_owned(),
            );
        }
        match format {
            Some(format) if errors.is_empty() => Ok(UploadIntent {
                filename: filename.to_owned(),
                format,
                file_size: self.file_size,
            }),
            _ => Err(errors),
        }
    }
}

/// How to upload the file: one request, straight to storage.
#[derive(Serialize)]
pub struct UploadIntentResponse {
    video_id: Uuid,
    upload_method: &'static str,
    upload_url: String,
    upload_headers: BTreeMap<&'static str, String>,
    expires_at: DateTime<Utc>,
}

impl UploadIntentResponse {
    pub fn new(video_id: Uuid, upload: UploadAuthorization) -> Self {
        Self {
            video_id,
            upload_method: upload.method,
            upload_url: upload.url,
            upload_headers: upload.headers,
            expires_at: upload.expires_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
pub struct PageRequest {
    limit: u32,
    pub offset: u32,
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            limit: 20,
            offset: 0,
        }
    }
}

impl PageRequest {
    pub fn limit(&self) -> u32 {
        self.limit.clamp(1, MAX_PAGE_SIZE)
    }
}

#[derive(Serialize)]
pub struct VideoListResponse {
    pub videos: Vec<VideoResponse>,
    /// In all pages together.
    pub total: i64,
    pub limit: u32,
    pub offset: u32,
}

/// What the owner may know about a video. Storage keys are not part of it.
#[derive(Serialize)]
pub struct VideoResponse {
    id: Uuid,
    original_filename: String,
    mime_type: VideoFormat,
    file_size: i64,
    duration_seconds: Option<f64>,
    width: Option<i32>,
    height: Option<i32>,
    status: VideoStatus,
    failure_reason: Option<String>,
    /// The owner deleted it, but its files are not gone from storage yet.
    deleting: bool,
    /// Temporary. Null until the video is ready.
    thumbnail_url: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl VideoResponse {
    pub fn new(video: Video, thumbnail_url: Option<String>) -> Self {
        Self {
            id: video.id,
            original_filename: video.original_filename,
            mime_type: video.format,
            file_size: video.file_size,
            duration_seconds: video.duration_seconds,
            width: video.width,
            height: video.height,
            status: video.status,
            failure_reason: video.failure_reason,
            deleting: video.deletion_requested_at.is_some(),
            thumbnail_url,
            created_at: video.created_at,
            updated_at: video.updated_at,
        }
    }
}
