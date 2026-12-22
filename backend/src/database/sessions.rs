use uuid::Uuid;

use super::DataStores;
use crate::{
    domain::User,
    security::session::{SESSION_LIFETIME, SessionTokenHash},
};

impl DataStores {
    /// Starts a session for the user. Also deletes the session it replaces in this browser
    /// and the user's expired ones, so dead rows do not pile up.
    pub async fn create_session(
        &self,
        user_id: Uuid,
        token: SessionTokenHash,
        replaced: Option<SessionTokenHash>,
    ) -> Result<(), sqlx::Error> {
        let mut transaction = self.postgres.begin().await?;
        sqlx::query(
            "DELETE FROM user_sessions
             WHERE session_token_hash = $1 OR (user_id = $2 AND expires_at <= now())",
        )
        .bind(replaced.as_ref().map(SessionTokenHash::as_bytes))
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
        // The database clock sets and checks expiry, so API clocks do not matter.
        sqlx::query(
            "INSERT INTO user_sessions (user_id, session_token_hash, expires_at)
             VALUES ($1, $2, now() + make_interval(secs => $3))",
        )
        .bind(user_id)
        .bind(token.as_bytes())
        .bind(SESSION_LIFETIME.as_secs_f64())
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await
    }

    /// The user a session belongs to; `None` when it does not exist or has expired.
    pub async fn find_session_user(
        &self,
        token: SessionTokenHash,
    ) -> Result<Option<User>, sqlx::Error> {
        sqlx::query_as(
            "SELECT users.id, users.email, users.created_at
             FROM user_sessions
             JOIN users ON users.id = user_sessions.user_id
             WHERE user_sessions.session_token_hash = $1 AND user_sessions.expires_at > now()",
        )
        .bind(token.as_bytes())
        .fetch_optional(&self.postgres)
        .await
    }

    /// Succeeds whether or not the session exists: either way it is gone afterwards.
    pub async fn delete_session(&self, token: SessionTokenHash) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM user_sessions WHERE session_token_hash = $1")
            .bind(token.as_bytes())
            .execute(&self.postgres)
            .await
            .map(|_| ())
    }
}
