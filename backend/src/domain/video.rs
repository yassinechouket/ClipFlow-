use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

/// Where a video is in its life:
/// `PENDING_UPLOAD → UPLOADED → PROCESSING → READY` or `FAILED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[sqlx(type_name = "TEXT", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum VideoStatus {
    PendingUpload,
    /// The file is in storage and waits for processing.
    Uploaded,
    Processing,
    Ready,
    Failed,
}

/// A row of `videos`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Video {
    pub id: Uuid,
    pub user_id: Uuid,
    pub storage_key: String,
    pub thumbnail_key: Option<String>,
    pub original_filename: String,
    #[sqlx(rename = "mime_type")]
    pub format: VideoFormat,
    pub file_size: i64,
    pub duration_seconds: Option<f64>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub status: VideoStatus,
    pub failure_reason: Option<String>,
    pub deletion_requested_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Video {
    /// Everything this video may have in storage. Computed rather than read from
    /// `thumbnail_key`, so it includes a thumbnail that was uploaded but never recorded.
    pub fn storage_keys(&self) -> [String; 2] {
        [
            self.storage_key.clone(),
            thumbnail_key(self.user_id, self.id),
        ]
    }
}

/// A file format ClipFlow accepts, and what the file must really contain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[sqlx(type_name = "TEXT")]
pub enum VideoFormat {
    #[serde(rename = "video/mp4")]
    #[sqlx(rename = "video/mp4")]
    Mp4,
    #[serde(rename = "video/quicktime")]
    #[sqlx(rename = "video/quicktime")]
    QuickTime,
    #[serde(rename = "video/webm")]
    #[sqlx(rename = "video/webm")]
    WebM,
}

impl VideoFormat {
    pub fn from_mime_type(mime_type: &str) -> Option<Self> {
        match mime_type {
            "video/mp4" => Some(Self::Mp4),
            "video/quicktime" => Some(Self::QuickTime),
            "video/webm" => Some(Self::WebM),
            _ => None,
        }
    }

    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::QuickTime => "video/quicktime",
            Self::WebM => "video/webm",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::QuickTime => "MOV",
            Self::WebM => "WebM",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::QuickTime => "mov",
            Self::WebM => "webm",
        }
    }

    /// What FFprobe calls the container. It does not tell MP4 from MOV, nor WebM from MKV.
    pub fn container(self) -> &'static str {
        match self {
            Self::Mp4 | Self::QuickTime => "mov,mp4,m4a,3gp,3g2,mj2",
            Self::WebM => "matroska,webm",
        }
    }

    /// Video codecs accepted in this format, by FFprobe's names.
    pub fn codecs(self) -> &'static [&'static str] {
        match self {
            Self::Mp4 => &["h264", "hevc", "av1", "vp9", "mpeg4"],
            Self::QuickTime => &["h264", "hevc", "prores", "mpeg4"],
            Self::WebM => &["vp8", "vp9", "av1"],
        }
    }
}

pub fn original_key(user_id: Uuid, video_id: Uuid, format: VideoFormat) -> String {
    format!("{user_id}/{video_id}/original.{}", format.extension())
}

pub fn thumbnail_key(user_id: Uuid, video_id: Uuid) -> String {
    format!("{user_id}/{video_id}/thumbnail.jpg")
}
