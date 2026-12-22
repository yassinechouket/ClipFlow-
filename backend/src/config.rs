//! Runtime configuration, read once at startup from environment variables.

use std::num::NonZeroU16;

use axum::http::HeaderValue;
use thiserror::Error;
use url::{Host, Url};

/// Holds connection URLs that contain credentials: never log it whole.
pub struct Config {
    pub api_host: String,
    pub api_port: u16,
    pub database_url: String,
    pub redis_url: String,
    pub frontend_origin: FrontendOrigin,
}

/// The one web origin whose pages may use the API with a session cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontendOrigin {
    header: HeaderValue,
    is_https: bool,
}

impl FrontendOrigin {
    /// Accepts `https://host[:port]`, and plain `http` for this machine only, so a
    /// deployed frontend cannot end up with session cookies that travel unencrypted.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let url = Url::parse(raw.trim()).map_err(|err| err.to_string())?;
        let is_https = match (url.scheme(), url.host()) {
            ("https", Some(_)) => true,
            ("http", Some(Host::Domain("localhost"))) => false,
            ("http", Some(Host::Ipv4(ip))) if ip.is_loopback() => false,
            ("http", Some(Host::Ipv6(ip))) if ip.is_loopback() => false,
            ("http", _) => return Err("http is only allowed for localhost, use https".to_owned()),
            _ => return Err("expected an http or https URL".to_owned()),
        };
        let origin = url.origin().ascii_serialization();
        // Only an origin is left once the trailing slash the parser adds is removed.
        if url.as_str().strip_suffix('/') != Some(origin.as_str()) {
            return Err("expected only scheme, host and port".to_owned());
        }
        let header = HeaderValue::from_str(&origin).map_err(|err| err.to_string())?;
        Ok(Self { header, is_https })
    }

    /// The value browsers send in the `Origin` header.
    pub fn header(&self) -> &HeaderValue {
        &self.header
    }

    pub fn is_https(&self) -> bool {
        self.is_https
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("environment variable {0} is required but not set")]
    Missing(&'static str),
    #[error("environment variable {name} is invalid: {reason}")]
    Invalid { name: &'static str, reason: String },
    #[error("could not read .env file: {0}")]
    Dotenv(String),
}

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8080;

/// Loads a `.env` file from the working directory or a parent folder into the
/// environment. The file is optional: outside local development, variables come
/// from the environment itself.
pub fn load_dotenv() -> Result<(), ConfigError> {
    match dotenvy::dotenv() {
        Ok(_) => Ok(()),
        Err(err) if err.not_found() => Ok(()),
        Err(err) => Err(dotenv_error(&err)),
    }
}

/// dotenvy quotes the offending line in its message; that line can hold a password,
/// so only the kind of problem is kept.
fn dotenv_error(err: &dotenvy::Error) -> ConfigError {
    ConfigError::Dotenv(match err {
        dotenvy::Error::Io(err) => err.to_string(),
        _ => "a line is not valid NAME=value syntax (quote values that contain spaces)".to_owned(),
    })
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Builds the configuration from any variable source, so tests need not touch
    /// the process environment.
    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let get = |name: &str| lookup(name).filter(|value| !value.trim().is_empty());
        let require = |name: &'static str| get(name).ok_or(ConfigError::Missing(name));

        let api_port = match get("API_PORT") {
            None => DEFAULT_PORT,
            Some(raw) => raw
                .trim()
                .parse::<NonZeroU16>()
                .map_err(|_| ConfigError::Invalid {
                    name: "API_PORT",
                    reason: format!("expected a port number (1-65535), got {raw:?}"),
                })?
                .get(),
        };

        Ok(Self {
            api_host: get("API_HOST").unwrap_or_else(|| DEFAULT_HOST.to_owned()),
            api_port,
            database_url: require("DATABASE_URL")?,
            redis_url: require("REDIS_URL")?,
            frontend_origin: FrontendOrigin::parse(&require("FRONTEND_ORIGIN")?).map_err(
                |reason| ConfigError::Invalid {
                    name: "FRONTEND_ORIGIN",
                    reason,
                },
            )?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config_from(vars: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_lookup(|name| vars.get(name).cloned())
    }

    const REQUIRED: [(&str, &str); 3] = [
        ("DATABASE_URL", "postgres://user:pass@localhost/db"),
        ("REDIS_URL", "redis://localhost:6379"),
        ("FRONTEND_ORIGIN", "http://localhost:3000"),
    ];

    #[test]
    fn uses_defaults_for_host_and_port() {
        let config = config_from(&REQUIRED).unwrap();
        assert_eq!(config.api_host, "127.0.0.1");
        assert_eq!(config.api_port, 8080);
    }

    #[test]
    fn reads_explicit_host_and_port() {
        let mut vars = REQUIRED.to_vec();
        vars.extend([("API_HOST", "0.0.0.0"), ("API_PORT", "9000")]);
        let config = config_from(&vars).unwrap();
        assert_eq!(config.api_host, "0.0.0.0");
        assert_eq!(config.api_port, 9000);
    }

    #[test]
    fn reports_a_missing_required_variable() {
        let err = config_from(&[("REDIS_URL", "redis://localhost")])
            .err()
            .unwrap();
        assert!(matches!(err, ConfigError::Missing("DATABASE_URL")));
    }

    #[test]
    fn treats_blank_values_as_missing() {
        let err = config_from(&[("DATABASE_URL", "postgres://x"), ("REDIS_URL", "  ")])
            .err()
            .unwrap();
        assert!(matches!(err, ConfigError::Missing("REDIS_URL")));
    }

    #[test]
    fn rejects_a_non_numeric_port() {
        let mut vars = REQUIRED.to_vec();
        vars.push(("API_PORT", "eighty"));
        let err = config_from(&vars).err().unwrap();
        assert!(matches!(
            err,
            ConfigError::Invalid {
                name: "API_PORT",
                ..
            }
        ));
    }

    #[test]
    fn rejects_port_zero() {
        let mut vars = REQUIRED.to_vec();
        vars.push(("API_PORT", "0"));
        let err = config_from(&vars).err();
        assert!(matches!(
            err,
            Some(ConfigError::Invalid {
                name: "API_PORT",
                ..
            })
        ));
    }

    #[test]
    fn normalizes_the_frontend_origin_to_what_browsers_send() {
        for (raw, sent) in [
            ("http://localhost:3000", "http://localhost:3000"),
            ("http://127.0.0.1:3000/", "http://127.0.0.1:3000"),
            ("https://App.Example.com:443/", "https://app.example.com"),
        ] {
            let origin = FrontendOrigin::parse(raw).unwrap();
            assert_eq!(origin.header(), sent);
            assert_eq!(origin.is_https(), sent.starts_with("https"));
        }
    }

    #[test]
    fn refuses_a_frontend_origin_that_is_not_one_or_is_not_encrypted() {
        for raw in [
            "http://app.example.com",
            "http://localhost.example.com",
            "https://app.example.com/login",
            "https://user:pass@app.example.com",
            "https://app.example.com?x=1",
            "ftp://app.example.com",
            "app.example.com",
            "*",
        ] {
            assert!(FrontendOrigin::parse(raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn a_malformed_dotenv_line_never_appears_in_the_error() {
        let file = "POSTGRES_PASSWORD=canary-pass word";
        let err = dotenvy::from_read_iter(file.as_bytes())
            .find_map(Result::err)
            .expect("an unquoted space is malformed");
        assert!(!dotenv_error(&err).to_string().contains("canary-pass"));
    }
}
