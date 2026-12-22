//! Password policy, and Argon2id hashing that does not block the async runtime.

use std::{collections::HashSet, sync::LazyLock, thread::available_parallelism};

use argon2::{
    Argon2,
    password_hash::{self, PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use thiserror::Error;
use tokio::{sync::Semaphore, task};

use crate::domain::Email;

const MIN_LENGTH: usize = 12;
const MAX_LENGTH: usize = 128;
const MIN_DISTINCT: usize = 5;

/// Hashing uses one core and 19 MiB, and anyone can trigger it. This keeps a burst of
/// logins from exhausting memory: the rest wait their turn.
static HASHING_SLOTS: LazyLock<Semaphore> =
    LazyLock::new(|| Semaphore::new(available_parallelism().map_or(1, |cores| cores.get())));

/// Checked when the email is unknown, so that login takes as long as for a known one.
static UNKNOWN_USER_HASH: LazyLock<Result<String, password_hash::Error>> =
    LazyLock::new(|| hash_blocking("no account has this password"));

#[derive(Debug, Error)]
pub enum PasswordError {
    #[error("password hashing failed: {0}")]
    Hash(#[from] password_hash::Error),
    #[error("password hashing task failed: {0}")]
    Task(#[from] task::JoinError),
}

/// Why a new password is refused; `None` when it is acceptable.
///
/// Asks for length rather than character classes, as NIST SP 800-63B recommends.
pub fn weakness(password: &str, email: Option<&Email>) -> Option<String> {
    let length = password.chars().count();
    if length < MIN_LENGTH {
        return Some(format!("must be at least {MIN_LENGTH} characters long"));
    }
    if length > MAX_LENGTH {
        return Some(format!("must be at most {MAX_LENGTH} characters long"));
    }
    if password.chars().collect::<HashSet<_>>().len() < MIN_DISTINCT {
        return Some(format!(
            "must contain at least {MIN_DISTINCT} different characters"
        ));
    }
    if email.is_some_and(|email| password.eq_ignore_ascii_case(email.as_str())) {
        return Some("must not be your email address".to_owned());
    }
    None
}

/// Hashes a password into a PHC string with a random salt.
pub async fn hash(password: String) -> Result<String, PasswordError> {
    run_blocking(move || hash_blocking(&password)).await
}

/// Whether `password` matches `stored_hash`. Pass `None` for an unknown user: the answer
/// is always `false`, after the same amount of work.
pub async fn verify(password: String, stored_hash: Option<String>) -> Result<bool, PasswordError> {
    run_blocking(move || match stored_hash {
        Some(hash) => verify_blocking(&password, &hash),
        None => {
            let hash = UNKNOWN_USER_HASH.as_ref().map_err(|err| *err)?;
            verify_blocking(&password, hash).map(|_| false)
        }
    })
    .await
}

async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, password_hash::Error> + Send + 'static,
) -> Result<T, PasswordError> {
    let slot = HASHING_SLOTS
        .acquire()
        .await
        .expect("the hashing semaphore is never closed");
    let result = task::spawn_blocking(move || {
        // Held by the work itself: it goes on even if the client disconnects.
        let _slot = slot;
        work()
    })
    .await?;
    Ok(result?)
}

/// The default parameters are Argon2id v19 with 19 MiB, 2 passes and 1 lane, the OWASP
/// recommendation.
fn hash_blocking(password: &str) -> Result<String, password_hash::Error> {
    let hash: PasswordHash = Argon2::default().hash_password(password.as_bytes())?;
    Ok(hash.to_string())
}

fn verify_blocking(password: &str, stored_hash: &str) -> Result<bool, password_hash::Error> {
    let hash = PasswordHash::new(stored_hash)?;
    match Argon2::default().verify_password(password.as_bytes(), &hash) {
        Ok(()) => Ok(true),
        Err(password_hash::Error::PasswordInvalid) => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_long_enough_password_without_character_class_rules() {
        assert_eq!(weakness("strong-password", None), None);
        assert_eq!(weakness("пароль-на-русском", None), None);
    }

    #[test]
    fn refuses_weak_passwords() {
        let email = Email::parse("someone@example.com").unwrap();
        let too_long = "abcdefgh".repeat(17);
        for weak in [
            "",
            "elevenchars",
            "ababababababab",
            "Someone@example.com",
            &too_long,
        ] {
            assert!(weakness(weak, Some(&email)).is_some(), "{weak:?}");
        }
    }

    #[tokio::test]
    async fn verifies_only_the_password_that_was_hashed() {
        let stored = hash("strong-password".to_owned()).await.unwrap();
        assert!(
            stored.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{stored}"
        );

        let verify = |password: &str, hash| verify(password.to_owned(), hash);
        assert!(
            verify("strong-password", Some(stored.clone()))
                .await
                .unwrap()
        );
        assert!(!verify("wrong-password", Some(stored)).await.unwrap());
        assert!(!verify("no account has this password", None).await.unwrap());
    }

    #[tokio::test]
    async fn hashes_of_the_same_password_differ() {
        let first = hash("strong-password".to_owned()).await.unwrap();
        let second = hash("strong-password".to_owned()).await.unwrap();
        assert_ne!(first, second);
    }
}
