use std::time::Duration;

use uuid::Uuid;

use super::DataStores;
use crate::domain::{Video, VideoFormat};

pub struct NewVideo<'a> {
    pub id: Uuid,
    pub user_id: Uuid,
    pub storage_key: &'a str,
    pub original_filename: &'a str,
    pub format: VideoFormat,
    pub file_size: i64,
}

/// What processing found out about a video.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessedVideo {
    pub thumbnail_key: String,
    pub duration_seconds: f64,
    pub width: i32,
    pub height: i32,
}

/// Queries on behalf of a user take the user's id: another user's video is not found.
impl DataStores {
    pub async fn create_video(&self, video: NewVideo<'_>) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO videos (id, user_id, storage_key, original_filename, mime_type, file_size)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(video.id)
        .bind(video.user_id)
        .bind(video.storage_key)
        .bind(video.original_filename)
        .bind(video.format)
        .bind(video.file_size)
        .execute(&self.postgres)
        .await
        .map(|_| ())
    }

    pub async fn find_video(&self, id: Uuid, user_id: Uuid) -> Result<Option<Video>, sqlx::Error> {
        sqlx::query_as("SELECT * FROM videos WHERE id = $1 AND user_id = $2")
            .bind(id)
            .bind(user_id)
            .fetch_optional(&self.postgres)
            .await
    }

    /// One page of the user's videos, newest first, and how many there are in all.
    pub async fn list_videos(
        &self,
        user_id: Uuid,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<Video>, i64), sqlx::Error> {
        let videos = sqlx::query_as(
            "SELECT * FROM videos WHERE user_id = $1
             ORDER BY created_at DESC, id DESC
             LIMIT $2 OFFSET $3",
        )
        .bind(user_id)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.postgres)
        .await?;
        let total = sqlx::query_scalar("SELECT count(*) FROM videos WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&self.postgres)
            .await?;
        Ok((videos, total))
    }

    /// `PENDING_UPLOAD → UPLOADED`, which puts the video in the processing queue. Returns
    /// whether this call made the change: of several at once, only one does.
    pub async fn mark_video_uploaded(&self, id: Uuid) -> Result<bool, sqlx::Error> {
        let result = sqlx::query(
            "UPDATE videos SET status = 'UPLOADED', updated_at = now()
             WHERE id = $1 AND status = 'PENDING_UPLOAD' AND deletion_requested_at IS NULL",
        )
        .bind(id)
        .execute(&self.postgres)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// `UPLOADED → PROCESSING` for the video that has waited longest. The caller has to
    /// process it; no other caller, in this process or another, gets the same one.
    pub async fn claim_uploaded_video(&self) -> Result<Option<Video>, sqlx::Error> {
        sqlx::query_as(
            "UPDATE videos SET status = 'PROCESSING', updated_at = now()
             WHERE id = (
                 SELECT id FROM videos
                 WHERE status = 'UPLOADED' AND deletion_requested_at IS NULL
                 ORDER BY updated_at
                 LIMIT 1
                 FOR UPDATE SKIP LOCKED
             )
             RETURNING *",
        )
        .fetch_optional(&self.postgres)
        .await
    }

    /// `PROCESSING → UPLOADED`: hands an interrupted video to the next process that asks.
    pub async fn release_video(&self, id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE videos SET status = 'UPLOADED', updated_at = now()
             WHERE id = $1 AND status = 'PROCESSING'",
        )
        .bind(id)
        .execute(&self.postgres)
        .await
        .map(|_| ())
    }

    /// `PROCESSING → READY`, with everything processing found, in one statement. Returns
    /// `false` when the video was deleted or given up on in the meantime.
    pub async fn mark_video_ready(
        &self,
        id: Uuid,
        processed: &ProcessedVideo,
    ) -> Result<bool, sqlx::Error> {
        let result = sqlx::query(
            "UPDATE videos
             SET status = 'READY', updated_at = now(),
                 thumbnail_key = $2, duration_seconds = $3, width = $4, height = $5
             WHERE id = $1 AND status = 'PROCESSING' AND deletion_requested_at IS NULL",
        )
        .bind(id)
        .bind(&processed.thumbnail_key)
        .bind(processed.duration_seconds)
        .bind(processed.width)
        .bind(processed.height)
        .execute(&self.postgres)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// `PROCESSING → FAILED`. The reason is shown to the owner.
    pub async fn mark_video_failed(&self, id: Uuid, reason: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE videos SET status = 'FAILED', updated_at = now(), failure_reason = $2
             WHERE id = $1 AND status = 'PROCESSING'",
        )
        .bind(id)
        .bind(reason)
        .execute(&self.postgres)
        .await
        .map(|_| ())
    }

    /// `PROCESSING → FAILED` for videos claimed longer ago than processing can take: the
    /// process that claimed them died. Returns how many there were.
    pub async fn fail_abandoned_videos(
        &self,
        older_than: Duration,
        reason: &str,
    ) -> Result<u64, sqlx::Error> {
        sqlx::query(
            "UPDATE videos SET status = 'FAILED', updated_at = now(), failure_reason = $2
             WHERE status = 'PROCESSING' AND updated_at < now() - make_interval(secs => $1)",
        )
        .bind(older_than.as_secs_f64())
        .bind(reason)
        .execute(&self.postgres)
        .await
        .map(|result| result.rows_affected())
    }

    /// Records that the owner wants the video gone. From here on it is not processed, and
    /// its row stays until its files are deleted.
    pub async fn request_video_deletion(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> Result<Option<Video>, sqlx::Error> {
        sqlx::query_as(
            "UPDATE videos SET deletion_requested_at = coalesce(deletion_requested_at, now())
             WHERE id = $1 AND user_id = $2
             RETURNING *",
        )
        .bind(id)
        .bind(user_id)
        .fetch_optional(&self.postgres)
        .await
    }

    /// Deletions that have not finished, oldest first.
    pub async fn unfinished_video_deletions(&self, limit: i64) -> Result<Vec<Video>, sqlx::Error> {
        sqlx::query_as(
            "SELECT * FROM videos WHERE deletion_requested_at IS NOT NULL
             ORDER BY deletion_requested_at
             LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&self.postgres)
        .await
    }

    /// The last step of a deletion, once the files are gone.
    pub async fn delete_video_row(&self, id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM videos WHERE id = $1 AND deletion_requested_at IS NOT NULL")
            .bind(id)
            .execute(&self.postgres)
            .await
            .map(|_| ())
    }
}
