use chrono::{DateTime, Utc};
use email_address::{EmailAddress, Options};
use uuid::Uuid;

/// Longest address SMTP can deliver to (RFC 5321).
const MAX_EMAIL_LENGTH: usize = 254;

/// A registered user. Leaves out the password hash, so code that holds a `User`
/// cannot leak it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub created_at: DateTime<Utc>,
}

/// A valid email address in its stored form: trimmed and lower case, so one mailbox
/// cannot register twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Email(String);

impl Email {
    /// Returns `None` for anything but a plain `name@domain.tld` address.
    ///
    /// Non-ASCII addresses are refused: look-alike letters would allow accounts whose
    /// addresses read the same.
    pub fn parse(raw: &str) -> Option<Self> {
        let email = raw.trim().to_ascii_lowercase();
        let options = Options::default()
            .with_required_tld()
            .without_domain_literal()
            .without_display_text();
        let valid = email.is_ascii()
            && email.len() <= MAX_EMAIL_LENGTH
            && EmailAddress::parse_with_options(&email, options).is_ok();
        valid.then_some(Self(email))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_addresses_trimmed_and_in_lower_case() {
        let email = Email::parse("  User.Name+tag@Example.COM ").unwrap();
        assert_eq!(email.as_str(), "user.name+tag@example.com");
    }

    #[test]
    fn refuses_what_is_not_a_plain_address() {
        let too_long = format!("{}@example.com", "a".repeat(250));
        for raw in [
            "",
            "user",
            "user@",
            "@example.com",
            "user@localhost",
            "user@@example.com",
            "us er@example.com",
            "user@example..com",
            "User <user@example.com>",
            "user@[127.0.0.1]",
            "us\u{0435}r@example.com",
            &too_long,
        ] {
            assert_eq!(Email::parse(raw), None, "{raw:?}");
        }
    }
}
