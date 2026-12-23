use std::time::Duration;

use axum::{
    Json,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

use super::dto::{
    PageRequest, UploadIntentRequest, UploadIntentResponse, VideoListResponse, VideoResponse,
};
use crate::{
    api::AppState,
    database::videos::NewVideo,
    domain::{self, Video, VideoStatus},
    error::ApiError,
    middleware::auth::CurrentUser,
    storage::StorageError,
    videos::deletion::{self, DeletionError},
};

const THUMBNAIL_URL_LIFETIME: Duration = Duration::from_secs(60 * 60);

type VideoId = Result<Path<Uuid>, PathRejection>;

/// `POST /upload-intents`: 201 with permission to upload one file straight to storage.
pub async fn create_upload_intent(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    body: Result<Json<UploadIntentRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<UploadIntentResponse>), ApiError> {
    let Json(request) = body?;
    let intent = request
        .validate(state.max_upload_bytes)
        .map_err(ApiError::Validation)?;

    // Random, so nobody can guess where a file is.
    let id = Uuid::new_v4();
    let storage_key = domain::original_key(user.id, id, intent.format);
    // First, so that a refusal leaves no row behind. The client learns of the permission only
    // if the row exists too.
    let upload = state
        .storage
        .authorize_upload(&storage_key, intent.format.mime_type())
        .await?;
    state
        .stores
        .create_video(NewVideo {
            id,
            user_id: user.id,
            storage_key: &storage_key,
            original_filename: &intent.filename,
            format: intent.format,
            file_size: intent.file_size,
        })
        .await?;
    tracing::info!(video_id = %id, user_id = %user.id, "video upload authorized");
    Ok((
        StatusCode::CREATED,
        Json(UploadIntentResponse::new(id, upload)),
    ))
}

/// `POST /{id}/complete`: 200 with the video. The browser says the upload is done; storage
/// decides whether it is. Repeating the call changes nothing.
pub async fn complete_upload(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    id: VideoId,
) -> Result<Json<VideoResponse>, ApiError> {
    let video = find(&state, id, user.id).await?;
    if video.deletion_requested_at.is_some() {
        return Err(ApiError::VideoNotFound);
    }
    if video.status == VideoStatus::PendingUpload {
        verify_upload(&state, &video).await?;
        if state.stores.mark_video_uploaded(video.id).await? {
            tracing::info!(video_id = %video.id, "video uploaded");
            state.processing.video_uploaded();
        }
    }
    // Read again: another request, or the processor, may be ahead of this one.
    let video = state
        .stores
        .find_video(video.id, user.id)
        .await?
        .ok_or(ApiError::VideoNotFound)?;
    Ok(Json(respond(&state, video).await))
}

async fn verify_upload(state: &AppState, video: &Video) -> Result<(), ApiError> {
    let object = match state.storage.object_info(&video.storage_key).await {
        Err(StorageError::ObjectNotFound) => return Err(ApiError::UploadMissing),
        result => result?,
    };
    if object.size == video.file_size {
        return Ok(());
    }
    tracing::warn!(
        video_id = %video.id,
        declared = video.file_size,
        actual = object.size,
        "the uploaded file does not have the declared size"
    );
    // An upload cannot replace an object, so the wrong one has to go before the right one can
    // be uploaded.
    state
        .storage
        .delete(std::slice::from_ref(&video.storage_key))
        .await?;
    Err(ApiError::UploadSizeMismatch)
}

/// `GET /?limit=20&offset=0`: the user's own videos, newest first.
pub async fn list(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    page: Result<Query<PageRequest>, QueryRejection>,
) -> Result<Json<VideoListResponse>, ApiError> {
    let Query(page) = page.map_err(|_| ApiError::InvalidQuery)?;
    let (videos, total) = state
        .stores
        .list_videos(user.id, page.limit(), page.offset)
        .await?;
    Ok(Json(VideoListResponse {
        videos: respond_all(&state, videos).await,
        total,
        limit: page.limit(),
        offset: page.offset,
    }))
}

/// `GET /{id}`: 404 for another user's video, as for one that does not exist.
pub async fn show(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    id: VideoId,
) -> Result<Json<VideoResponse>, ApiError> {
    let video = find(&state, id, user.id).await?;
    Ok(Json(respond(&state, video).await))
}

/// `DELETE /{id}`: 204 when the video and its files are gone. 202 with the video when storage
/// did not cooperate: the processor keeps trying, and the video shows as `deleting` until then.
pub async fn delete(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    id: VideoId,
) -> Result<Response, ApiError> {
    let Path(id) = id.map_err(|_| ApiError::VideoNotFound)?;
    let video = state
        .stores
        .request_video_deletion(id, user.id)
        .await?
        .ok_or(ApiError::VideoNotFound)?;
    match deletion::finish(&state.stores, &state.storage, &video).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(DeletionError::Storage(err)) => {
            tracing::error!(video_id = %video.id, error = %err, "files not deleted, will retry");
            let body = Json(VideoResponse::new(video, None));
            Ok((StatusCode::ACCEPTED, body).into_response())
        }
        Err(DeletionError::Database(err)) => Err(err.into()),
    }
}

async fn find(state: &AppState, id: VideoId, user_id: Uuid) -> Result<Video, ApiError> {
    // An id that is not a UUID is just one more video that does not exist.
    let Path(id) = id.map_err(|_| ApiError::VideoNotFound)?;
    state
        .stores
        .find_video(id, user_id)
        .await?
        .ok_or(ApiError::VideoNotFound)
}

async fn respond(state: &AppState, video: Video) -> VideoResponse {
    respond_all(state, vec![video]).await.remove(0)
}

/// Adds links to the thumbnails. A video without its picture is better than no answer, so a
/// storage failure is only logged.
async fn respond_all(state: &AppState, videos: Vec<Video>) -> Vec<VideoResponse> {
    let keys: Vec<&str> = videos
        .iter()
        .filter(|video| video.deletion_requested_at.is_none())
        .filter_map(|video| video.thumbnail_key.as_deref())
        .collect();
    let mut urls = state
        .storage
        .signed_download_urls(&keys, THUMBNAIL_URL_LIFETIME)
        .await
        .inspect_err(|err| tracing::warn!(error = %err, "could not sign thumbnail links"))
        .unwrap_or_default();
    videos
        .into_iter()
        .map(|video| {
            let url = video
                .thumbnail_key
                .as_ref()
                .and_then(|key| urls.remove(key));
            VideoResponse::new(video, url)
        })
        .collect()
}
