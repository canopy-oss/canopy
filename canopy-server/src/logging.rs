use std::{
    fmt,
    io::{self, IsTerminal},
    str::FromStr,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing_subscriber::{
    EnvFilter, fmt as tracing_fmt, layer::SubscriberExt, util::SubscriberInitExt,
};

/// Default `RUST_LOG` filter applied when the environment variable is unset or empty.
pub const DEFAULT_LOG_FILTER: &str = "info,sqlx=warn";

/// Output format for `canopy-server` logs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Json,
    Pretty,
}

/// Error returned when parsing a [`LogFormat`] from a string.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid log format `{0}` (expected `json` or `pretty`)")]
pub struct ParseLogFormatError(String);

impl FromStr for LogFormat {
    type Err = ParseLogFormatError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "json" => Ok(Self::Json),
            "pretty" => Ok(Self::Pretty),
            _ => Err(ParseLogFormatError(raw.to_owned())),
        }
    }
}

impl fmt::Display for LogFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json => f.write_str("json"),
            Self::Pretty => f.write_str("pretty"),
        }
    }
}

/// Resolves an [`EnvFilter`] from an optional `RUST_LOG` directive string, falling back to [`DEFAULT_LOG_FILTER`].
pub fn resolve_env_filter(rust_log: Option<&str>) -> anyhow::Result<EnvFilter> {
    match rust_log.map(str::trim).filter(|value| !value.is_empty()) {
        Some(directives) => EnvFilter::try_new(directives)
            .with_context(|| format!("parse RUST_LOG filter `{directives}`")),
        None => Ok(EnvFilter::new(DEFAULT_LOG_FILTER)),
    }
}

/// Initializes the global `tracing` subscriber using `RUST_LOG` and the configured [`LogFormat`].
pub fn init_tracing(format: LogFormat) -> anyhow::Result<()> {
    let rust_log = match std::env::var("RUST_LOG") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(error).context("read RUST_LOG"),
    };

    let filter = resolve_env_filter(rust_log.as_deref())?;

    match format {
        LogFormat::Json => {
            tracing_subscriber::registry()
                .with(filter)
                .with(tracing_fmt::layer().json())
                .try_init()
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        }
        LogFormat::Pretty => {
            let ansi = io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();

            tracing_subscriber::registry()
                .with(filter)
                .with(
                    tracing_fmt::layer()
                        .with_ansi(ansi)
                        .pretty()
                        .with_file(false)
                        .with_line_number(false),
                )
                .try_init()
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter;

    use super::*;

    #[derive(Clone, Default)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    impl SharedBuffer {
        fn contents(&self) -> String {
            let bytes = self.0.lock().unwrap().clone();

            String::from_utf8(bytes).unwrap()
        }
    }

    struct BufferWriter(Arc<Mutex<Vec<u8>>>);

    impl io::Write for BufferWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);

            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for SharedBuffer {
        type Writer = BufferWriter;

        fn make_writer(&'a self) -> Self::Writer {
            BufferWriter(self.0.clone())
        }
    }

    #[test]
    fn defaults_to_json_and_parses_supported_formats() {
        assert_eq!(LogFormat::default(), LogFormat::Json);
        assert_eq!("json".parse::<LogFormat>().unwrap(), LogFormat::Json);
        assert_eq!("PRETTY".parse::<LogFormat>().unwrap(), LogFormat::Pretty);
        assert_eq!(" pretty ".parse::<LogFormat>().unwrap(), LogFormat::Pretty);
        assert!("yaml".parse::<LogFormat>().is_err());
        assert_eq!(LogFormat::Json.to_string(), "json");
        assert_eq!(LogFormat::Pretty.to_string(), "pretty");
    }

    #[test]
    fn resolves_env_filter_with_default_and_validates_overrides() {
        let expected_default = EnvFilter::new(DEFAULT_LOG_FILTER).to_string();
        let default_filter = resolve_env_filter(None).unwrap();

        assert_eq!(default_filter.to_string(), expected_default);

        let blank_filter = resolve_env_filter(Some("   ")).unwrap();

        assert_eq!(blank_filter.to_string(), expected_default);

        let custom_filter = resolve_env_filter(Some("warn,canopy_server=debug")).unwrap();

        assert_eq!(
            custom_filter.to_string(),
            EnvFilter::new("warn,canopy_server=debug").to_string()
        );

        assert!(resolve_env_filter(Some("canopy_server[bad")).is_err());
    }

    #[test]
    fn json_subscriber_emits_structured_json_and_respects_env_filter() {
        let buffer = SharedBuffer::default();
        let filter = resolve_env_filter(Some("info")).unwrap();

        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(buffer.clone())
            .json()
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("hidden debug log");
            tracing::info!(port = 3000, "listening");
        });

        let output = buffer.contents();
        let lines: Vec<&str> = output.lines().collect();

        assert_eq!(lines.len(), 1);

        let event: serde_json::Value = serde_json::from_str(lines[0]).unwrap();

        assert_eq!(event["level"], "INFO");
        assert_eq!(event["fields"]["message"], "listening");
        assert_eq!(event["fields"]["port"], 3000);
    }

    #[test]
    fn pretty_subscriber_emits_human_readable_output() {
        let buffer = SharedBuffer::default();
        let filter = resolve_env_filter(Some("info")).unwrap();

        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(buffer.clone())
            .with_ansi(false)
            .pretty()
            .with_file(false)
            .with_line_number(false)
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("hidden debug log");
            tracing::info!(port = 3000, "listening");
        });

        let output = buffer.contents();

        assert!(!output.contains("hidden debug log"));
        assert!(output.contains("INFO"));
        assert!(output.contains("listening"));
        assert!(output.contains("3000"));
        assert!(serde_json::from_str::<serde_json::Value>(&output).is_err());
    }
}
