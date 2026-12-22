//! Session tokens and the cookie that carries them.

use std::time::Duration;

use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

use crate::config::FrontendOrigin;

/// How long a login lasts. Fixed: activity does not extend it.
pub const SESSION_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const TOKEN_BYTES: usize = 32;

/// The secret that identifies a session: 256 random bits, known only to the browser.
///
/// Has no `Debug` or `Serialize`, so it cannot end up in a log or a JSON response.
pub struct SessionToken(String);

/// SHA-256 of a [`SessionToken`]: what the database stores. A fast hash is enough because
/// the token is random; there is nothing to guess, unlike a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTokenHash([u8; 32]);

impl SessionToken {
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = [0; TOKEN_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(BASE64_URL_SAFE_NO_PAD.encode(bytes)))
    }

    pub fn hash(&self) -> SessionTokenHash {
        SessionTokenHash(Sha256::digest(self.0.as_bytes()).into())
    }
}

impl SessionTokenHash {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Reads and writes the session cookie.
#[derive(Debug, Clone, Copy)]
pub struct SessionCookie {
    secure: bool,
}

impl SessionCookie {
    /// `Secure` is left out only for a frontend on plain HTTP, which [`FrontendOrigin`]
    /// accepts on the local machine only.
    pub fn new(frontend: &FrontendOrigin) -> Self {
        Self {
            secure: frontend.is_https(),
        }
    }

    /// Browsers accept a `__Host-` cookie only over HTTPS and only from this exact host, so
    /// a sibling subdomain cannot plant a session of its own.
    fn name(self) -> &'static str {
        if self.secure {
            "__Host-clipflow_session"
        } else {
            "clipflow_session"
        }
    }

    /// The token in the request's cookies, whatever its value: only the database knows
    /// whether it is valid.
    pub fn read(self, jar: &CookieJar) -> Option<SessionToken> {
        jar.get(self.name())
            .map(|cookie| SessionToken(cookie.value().to_owned()))
    }

    pub fn issue(self, token: SessionToken) -> Cookie<'static> {
        self.build(token.0, SESSION_LIFETIME)
    }

    /// A cookie that makes the browser delete the session cookie.
    pub fn clear(self) -> Cookie<'static> {
        self.build(String::new(), Duration::ZERO)
    }

    fn build(self, value: String, max_age: Duration) -> Cookie<'static> {
        let max_age = max_age
            .try_into()
            .expect("a session lifetime is a few days");
        Cookie::build((self.name(), value))
            .path("/")
            .http_only(true)
            .secure(self.secure)
            // Lax, not Strict: OAuth redirects from other sites must arrive logged in.
            .same_site(SameSite::Lax)
            .max_age(max_age)
            .build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_and_carry_256_bits() {
        let first = SessionToken::generate().unwrap();
        let second = SessionToken::generate().unwrap();
        assert_ne!(first.0, second.0);
        assert_eq!(BASE64_URL_SAFE_NO_PAD.decode(&first.0).unwrap().len(), 32);
    }

    #[test]
    fn an_https_frontend_gets_a_secure_host_only_cookie() {
        let origin = FrontendOrigin::parse("https://app.example.com").unwrap();
        let cookie = SessionCookie::new(&origin).issue(SessionToken::generate().unwrap());
        let cookie = cookie.to_string();
        assert!(cookie.starts_with("__Host-clipflow_session="), "{cookie}");
        assert!(cookie.contains("; Secure"), "{cookie}");
        assert!(cookie.contains("; Path=/"), "{cookie}");
        assert!(!cookie.contains("Domain"), "{cookie}");
    }
}
