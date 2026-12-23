CREATE TABLE videos (
    id                    UUID             PRIMARY KEY,
    -- Not ON DELETE CASCADE: losing the row would lose track of the files in storage. An
    -- account's videos have to be deleted before the account.
    user_id               UUID             NOT NULL REFERENCES users (id),
    -- Paths inside the storage bucket, chosen by the API and never by a client.
    storage_key           TEXT             NOT NULL UNIQUE,
    thumbnail_key         TEXT             UNIQUE,
    -- For display only: never part of a path or a command.
    original_filename     TEXT             NOT NULL CHECK (original_filename <> ''),
    mime_type             TEXT             NOT NULL CHECK (mime_type IN ('video/mp4', 'video/quicktime', 'video/webm')),
    file_size             BIGINT           NOT NULL CHECK (file_size > 0),
    -- Measured by FFprobe; unknown until the video is READY.
    duration_seconds      DOUBLE PRECISION CHECK (duration_seconds > 0),
    width                 INTEGER          CHECK (width > 0),
    height                INTEGER          CHECK (height > 0),
    status                TEXT             NOT NULL DEFAULT 'PENDING_UPLOAD'
        CHECK (status IN ('PENDING_UPLOAD', 'UPLOADED', 'PROCESSING', 'READY', 'FAILED')),
    -- Shown to the owner.
    failure_reason        TEXT,
    -- Set before the files are deleted from storage, so a deletion that fails halfway is
    -- known and finished later.
    deletion_requested_at TIMESTAMPTZ,
    created_at            TIMESTAMPTZ      NOT NULL DEFAULT now(),
    -- Changes with the status. For a PROCESSING video: when processing started.
    updated_at            TIMESTAMPTZ      NOT NULL DEFAULT now(),

    -- A user's videos live in that user's folder.
    CHECK (starts_with(storage_key, user_id || '/' || id || '/')),
    CHECK (starts_with(thumbnail_key, user_id || '/' || id || '/')),
    CHECK ((status = 'FAILED') = (failure_reason IS NOT NULL)),
    CHECK (status <> 'READY' OR num_nulls(thumbnail_key, duration_seconds, width, height) = 0)
);

-- A user's videos, newest first.
CREATE INDEX videos_user_id_created_at_idx ON videos (user_id, created_at DESC, id DESC);
-- What the processor looks for. Finished videos, nearly all of them, are not in it.
CREATE INDEX videos_unprocessed_idx ON videos (status, updated_at) WHERE status IN ('UPLOADED', 'PROCESSING');
CREATE INDEX videos_deletion_requested_idx ON videos (deletion_requested_at) WHERE deletion_requested_at IS NOT NULL;
