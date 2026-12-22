use super::DataStores;
use crate::domain::{Email, User};

/// What login needs: the user, and the hash to check the password against.
#[derive(sqlx::FromRow)]
pub struct UserCredentials {
    #[sqlx(flatten)]
    pub user: User,
    pub password_hash: String,
}

impl DataStores {
    /// Returns `None` when the email is already registered. The unique constraint decides,
    /// so two simultaneous registrations cannot both succeed.
    pub async fn create_user(
        &self,
        email: &Email,
        password_hash: &str,
    ) -> Result<Option<User>, sqlx::Error> {
        sqlx::query_as(
            "INSERT INTO users (email, password_hash) VALUES ($1, $2)
             ON CONFLICT (email) DO NOTHING
             RETURNING id, email, created_at",
        )
        .bind(email.as_str())
        .bind(password_hash)
        .fetch_optional(&self.postgres)
        .await
    }

    pub async fn find_credentials(
        &self,
        email: &Email,
    ) -> Result<Option<UserCredentials>, sqlx::Error> {
        sqlx::query_as("SELECT id, email, created_at, password_hash FROM users WHERE email = $1")
            .bind(email.as_str())
            .fetch_optional(&self.postgres)
            .await
    }
}
