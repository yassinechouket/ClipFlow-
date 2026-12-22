CREATE TABLE user_sessions (
    id                 UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id            UUID        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- SHA-256 of the token in the browser's cookie. The token itself is never stored.
    session_token_hash BYTEA       NOT NULL UNIQUE CHECK (octet_length(session_token_hash) = 32),
    expires_at         TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (expires_at > created_at)
);

-- Serves the cascade from users and the removal of a user's expired sessions.
-- Lookups by token use the unique index.
CREATE INDEX user_sessions_user_id_expires_at_idx ON user_sessions (user_id, expires_at);
