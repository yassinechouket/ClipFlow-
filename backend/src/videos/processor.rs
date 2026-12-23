//! The background worker that turns uploaded videos into ready ones.
//!
//! The queue is the `videos` table: an `UPLOADED` row waits, and claiming it is one atomic
//! update. So a restart loses nothing, and several processors, in one process or many, never
//! take the same video.

use std::{sync::Arc, time::Duration};

use tempfile::TempDir;
use thiserror::Error;
use tokio::{
    sync::Notify,
    time::{Instant, sleep, timeout_at},
};

use super::{
    deletion,
    media::{MediaError, MediaTools},
};
use crate::{
    config::VideoConfig,
    database::{DataStores, videos::ProcessedVideo},
    domain::{Video, thumbnail_key},
    storage::{Storage, StorageError},
};

/// How often to look for work nobody announced: from another process, or left by a failure.
const POLL_INTERVAL: Duration = Duration::from_secs(30);
const STORAGE_ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(500);
const DELETIONS_PER_ROUND: i64 = 20;

const INTERRUPTED: &str = "Processing was interrupted. Delete the video and upload it again.";

/// Tells the processor that a video was uploaded, so it does not have to wait for its next
/// look. Losing the message is harmless.
#[derive(Clone, Default)]
pub struct ProcessingSignal(Arc<Notify>);

impl ProcessingSignal {
    pub fn video_uploaded(&self) {
        self.0.notify_one();
    }
}

pub struct VideoProcessor {
    stores: DataStores,
    storage: Storage,
    tools: MediaTools,
    timeout: Duration,
    signal: ProcessingSignal,
}

#[derive(Debug, Error)]
enum ProcessingError {
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("could not create a temporary folder: {0}")]
    TempDir(#[source] std::io::Error),
}

impl ProcessingError {
    /// What the owner gets to read.
    fn reason(&self) -> &str {
        match self {
            Self::Media(MediaError::Rejected(reason)) => reason,
            Self::Media(MediaError::TimedOut) => "Processing the video took too long.",
            Self::Storage(StorageError::ObjectNotFound) => {
                "The uploaded file is no longer in storage."
            }
            Self::Media(MediaError::Unavailable { .. }) | Self::Storage(_) | Self::TempDir(_) => {
                "Something went wrong on our side while processing the video. \
                 Delete it and upload it again."
            }
        }
    }
}

impl VideoProcessor {
    pub fn new(
        stores: DataStores,
        storage: Storage,
        config: &VideoConfig,
        signal: ProcessingSignal,
    ) -> Self {
        Self {
            stores,
            storage,
            tools: MediaTools::new(config),
            timeout: config.processing_timeout,
            signal,
        }
    }

    /// Works until `shutdown` resolves. A video that is being processed then goes back to the
    /// queue.
    pub async fn run(self, shutdown: impl Future<Output = ()>) {
        tokio::pin!(shutdown);
        loop {
            self.clean_up().await;
            while let Some(video) = self.claim().await {
                tokio::select! {
                    () = self.process(&video) => {}
                    () = &mut shutdown => {
                        self.release(&video).await;
                        return;
                    }
                }
            }
            tokio::select! {
                () = self.signal.0.notified() => {}
                () = sleep(POLL_INTERVAL) => {}
                () = &mut shutdown => return,
            }
        }
    }

    /// The video that has waited longest. It is this processor's job from now on.
    pub async fn claim(&self) -> Option<Video> {
        self.stores
            .claim_uploaded_video()
            .await
            .inspect_err(|err| tracing::error!(error = %err, "could not look for uploaded videos"))
            .ok()
            .flatten()
    }

    async fn release(&self, video: &Video) {
        match self.stores.release_video(video.id).await {
            Ok(()) => tracing::info!(video_id = %video.id, "processing stopped, video requeued"),
            Err(err) => {
                tracing::error!(video_id = %video.id, error = %err, "could not requeue the video");
            }
        }
    }

    /// Takes a claimed video to `READY` or `FAILED`.
    ///
    /// If the database fails at the end, the video stays `PROCESSING` until
    /// [`clean_up`](Self::clean_up) gives up on it.
    pub async fn process(&self, video: &Video) {
        let started = Instant::now();
        let recorded = match self.examine(video, started + self.timeout).await {
            Ok(processed) => self.finish(video, &processed).await,
            Err(err) => {
                tracing::warn!(video_id = %video.id, error = %err, "video processing failed");
                self.stores.mark_video_failed(video.id, err.reason()).await
            }
        };
        match recorded {
            Ok(()) => tracing::info!(
                video_id = %video.id,
                elapsed_ms = started.elapsed().as_millis(),
                "video processed"
            ),
            Err(err) => tracing::error!(
                video_id = %video.id,
                error = %err,
                "could not record the result of processing"
            ),
        }
    }

    async fn finish(&self, video: &Video, processed: &ProcessedVideo) -> Result<(), sqlx::Error> {
        if self.stores.mark_video_ready(video.id, processed).await? {
            return Ok(());
        }
        // The video was deleted while this ran, maybe before the thumbnail was uploaded.
        tracing::info!(video_id = %video.id, "video is gone, removing its thumbnail");
        let thumbnail = std::slice::from_ref(&processed.thumbnail_key);
        if let Err(err) = self.storage.delete(thumbnail).await {
            tracing::error!(
                key = processed.thumbnail_key,
                error = %err,
                "a thumbnail without a video was left in storage"
            );
        }
        Ok(())
    }

    /// Downloads the file, checks it, and stores a thumbnail.
    async fn examine(
        &self,
        video: &Video,
        deadline: Instant,
    ) -> Result<ProcessedVideo, ProcessingError> {
        // Deleted with everything in it when this function returns, whatever the outcome.
        let folder = TempDir::with_prefix("clipflow-").map_err(ProcessingError::TempDir)?;
        let original = folder.path().join("original");

        with_retries(deadline, || {
            self.storage
                .download(&video.storage_key, &original, video.file_size)
        })
        .await?;
        let info = self
            .tools
            .inspect(&original, video.format, deadline)
            .await?;
        tracing::info!(
            video_id = %video.id,
            codec = info.video_codec,
            audio = info.audio_codec.as_deref().unwrap_or("none"),
            duration = info.duration_seconds,
            width = info.width,
            height = info.height,
            "video inspected"
        );
        let image = self
            .tools
            .thumbnail(
                &original,
                &info,
                &folder.path().join("thumbnail.jpg"),
                deadline,
            )
            .await?;

        let thumbnail_key = thumbnail_key(video.user_id, video.id);
        let uploaded = with_retries(deadline, || {
            self.storage
                .upload(&thumbnail_key, "image/jpeg", image.clone())
        })
        .await;
        match uploaded {
            // Only this processor writes this key, always from the same file: an earlier
            // attempt got through without us learning of it.
            Ok(()) | Err(ProcessingError::Storage(StorageError::AlreadyExists)) => {}
            Err(err) => return Err(err),
        }

        Ok(ProcessedVideo {
            thumbnail_key,
            duration_seconds: info.duration_seconds,
            width: info.width,
            height: info.height,
        })
    }

    /// Gives up on videos whose processor died, and finishes deletions that failed.
    pub async fn clean_up(&self) {
        // A living processor stops at its timeout. Twice that leaves room to record the result.
        match self
            .stores
            .fail_abandoned_videos(self.timeout * 2, INTERRUPTED)
            .await
        {
            Ok(0) => {}
            Ok(count) => tracing::warn!(count, "gave up on videos whose processing never ended"),
            Err(err) => tracing::error!(error = %err, "could not look for abandoned videos"),
        }

        let unfinished = self
            .stores
            .unfinished_video_deletions(DELETIONS_PER_ROUND)
            .await
            .inspect_err(|err| tracing::error!(error = %err, "could not look for deletions"))
            .unwrap_or_default();
        for video in unfinished {
            if let Err(err) = deletion::finish(&self.stores, &self.storage, &video).await {
                tracing::error!(video_id = %video.id, error = %err, "deletion failed again");
                // The others would most likely fail too. The next round tries again.
                break;
            }
        }
    }
}

/// Repeats a storage operation that failed for a temporary reason, within the deadline.
async fn with_retries<T, F>(
    deadline: Instant,
    mut operation: impl FnMut() -> F,
) -> Result<T, ProcessingError>
where
    F: Future<Output = Result<T, StorageError>>,
{
    let attempts = async {
        let mut attempt = 1;
        loop {
            match operation().await {
                Err(err) if err.is_temporary() && attempt < STORAGE_ATTEMPTS => {
                    tracing::warn!(error = %err, attempt, "storage failed, trying again");
                    sleep(RETRY_DELAY * attempt).await;
                    attempt += 1;
                }
                result => return result,
            }
        }
    };
    match timeout_at(deadline, attempts).await {
        Ok(result) => Ok(result?),
        Err(_) => Err(MediaError::TimedOut.into()),
    }
}
