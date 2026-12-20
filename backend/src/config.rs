//! Runtime configuration, read once at startup from environment variables.

use thiserror::Error;

/// Holds connection URLs that contain credentials: never log it whole.
pub struct Config {
    pub api_host: String,
    pub api_port: u16,
    pub database_url: String,
    pub redis_url: String,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("environment variable {0} is required but not set")]
    Missing(&'static str),
    #[error("environment variable {name} is invalid: {reason}")]
    Invalid { name: &'static str, reason: String },
}

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8080;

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
            Some(raw) => raw.trim().parse().map_err(|_| ConfigError::Invalid {
                name: "API_PORT",
                reason: format!("expected a port number (1-65535), got {raw:?}"),
            })?,
        };

        Ok(Self {
            api_host: get("API_HOST").unwrap_or_else(|| DEFAULT_HOST.to_owned()),
            api_port,
            database_url: require("DATABASE_URL")?,
            redis_url: require("REDIS_URL")?,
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

    const REQUIRED: [(&str, &str); 2] = [
        ("DATABASE_URL", "postgres://user:pass@localhost/db"),
        ("REDIS_URL", "redis://localhost:6379"),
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
}
