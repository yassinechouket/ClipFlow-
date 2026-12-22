//! Structured logging, filtered by `RUST_LOG`.

use tracing_subscriber::EnvFilter;

const DEFAULT_FILTER: &str = "clipflow_api=info,tower_http=info,warn";

pub fn init() {
    let (filter, problem) = filter(std::env::var("RUST_LOG").ok().as_deref());
    tracing_subscriber::fmt().with_env_filter(filter).init();
    if let Some(problem) = problem {
        tracing::warn!(%problem, "RUST_LOG is invalid, using the default log filter");
    }
}

/// The filter to use for a `RUST_LOG` value, and what was wrong with that value
/// if the default had to be used instead.
pub(crate) fn filter(rust_log: Option<&str>) -> (EnvFilter, Option<String>) {
    let default = || EnvFilter::new(DEFAULT_FILTER);
    match rust_log.filter(|value| !value.trim().is_empty()) {
        None => (default(), None),
        Some(value) => match EnvFilter::try_new(value) {
            Ok(filter) => (filter, None),
            Err(err) => (default(), Some(err.to_string())),
        },
    }
}

/// Captures what the current thread logs.
///
/// Every test that sends requests uses it, not only those that read the log: tracing
/// decides once per process whether a log statement is on, so a parallel test without a
/// subscriber could turn request logging off for the rest.
#[cfg(test)]
pub(crate) mod capture {
    use std::sync::{Arc, Mutex};

    use tracing::subscriber::DefaultGuard;
    use tracing_subscriber::EnvFilter;

    #[derive(Clone, Default)]
    struct LogBuffer(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Captures until dropped.
    pub(crate) struct CapturedLog {
        output: LogBuffer,
        _guard: DefaultGuard,
    }

    impl CapturedLog {
        pub(crate) fn start(filter: EnvFilter) -> Self {
            let output = LogBuffer::default();
            let writer = output.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .finish();
            Self {
                output,
                _guard: tracing::subscriber::set_default(subscriber),
            }
        }

        pub(crate) fn text(&self) -> String {
            String::from_utf8(self.output.0.lock().unwrap().clone()).unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_an_invalid_rust_log() {
        let (used, problem) = filter(Some("clipflow_api=notalevel"));
        assert_eq!(used.to_string(), EnvFilter::new(DEFAULT_FILTER).to_string());
        assert!(problem.is_some());
    }

    #[test]
    fn accepts_a_valid_or_missing_rust_log() {
        assert_eq!(filter(Some("debug")).1, None);
        assert_eq!(filter(None).1, None);
        assert_eq!(filter(Some("")).1, None);
    }
}
