//! Deleting a video from two systems that cannot share a transaction.
//!
//! 1. The row is marked (`deletion_requested_at`). From then on nothing processes the video.
//! 2. Its files are deleted from storage. Files that are already gone are fine.
//! 3. The row is deleted.
//!
//! Whatever fails, the marked row still says which files to delete, and every step can be
//! repeated. The video processor finishes what a request could not.

use thiserror::Error;

use crate::{
    database::DataStores,
    domain::Video,
    storage::{Storage, StorageError},
};

#[derive(Debug, Error)]
pub enum DeletionError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Steps 2 and 3, for a video that is already marked.
pub async fn finish(
    stores: &DataStores,
    storage: &Storage,
    video: &Video,
) -> Result<(), DeletionError> {
    storage.delete(&video.storage_keys()).await?;
    stores.delete_video_row(video.id).await?;
    tracing::info!(video_id = %video.id, "video deleted");
    Ok(())
}
