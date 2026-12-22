//! Validated Redis Pub/Sub channel prefix.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// Default Redis Pub/Sub channel prefix.
pub const DEFAULT_CHANNEL_PREFIX: &str = "canopy:events";

/// Rejection error returned when parsing a [`ChannelPrefix`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidChannelPrefix {
    #[error("channel prefix must not be empty")]
    Empty,
    #[error("channel prefix must not contain whitespace")]
    ContainsWhitespace,
}

/// Validated non-empty Redis Pub/Sub channel prefix containing no whitespace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ChannelPrefix(String);

impl ChannelPrefix {
    /// Parses and validates a channel prefix.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidChannelPrefix> {
        let value = value.into();

        if value.is_empty() {
            return Err(InvalidChannelPrefix::Empty);
        }

        if value.chars().any(char::is_whitespace) {
            return Err(InvalidChannelPrefix::ContainsWhitespace);
        }

        Ok(Self(value))
    }

    /// Returns the prefix as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ChannelPrefix {
    fn default() -> Self {
        Self(DEFAULT_CHANNEL_PREFIX.into())
    }
}

impl AsRef<str> for ChannelPrefix {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ChannelPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ChannelPrefix {
    type Err = InvalidChannelPrefix;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for ChannelPrefix {
    type Error = InvalidChannelPrefix;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for ChannelPrefix {
    type Error = InvalidChannelPrefix;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ChannelPrefix> for String {
    fn from(value: ChannelPrefix) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_uses_canopy_events_prefix() {
        assert_eq!(ChannelPrefix::default().as_str(), DEFAULT_CHANNEL_PREFIX);
    }

    #[test]
    fn parses_valid_prefixes() {
        for value in ["canopy:events", "prod:events", "app_1.events"] {
            let prefix: ChannelPrefix = value.parse().unwrap();

            assert_eq!(prefix.as_str(), value);
            assert_eq!(prefix.to_string(), value);
        }
    }

    #[test]
    fn rejects_empty_and_whitespace_prefixes() {
        assert_eq!(ChannelPrefix::new(""), Err(InvalidChannelPrefix::Empty));

        for value in [" ", "bad prefix", "bad\tprefix", "bad\nprefix"] {
            assert_eq!(
                ChannelPrefix::new(value),
                Err(InvalidChannelPrefix::ContainsWhitespace),
                "{value:?}"
            );
        }
    }

    #[test]
    fn serde_round_trips_and_rejects_invalid_values() {
        let prefix: ChannelPrefix = serde_json::from_str("\"prod:events\"").unwrap();

        assert_eq!(prefix.as_str(), "prod:events");
        assert_eq!(serde_json::to_string(&prefix).unwrap(), "\"prod:events\"");

        assert!(serde_json::from_str::<ChannelPrefix>("\"\"").is_err());
        assert!(serde_json::from_str::<ChannelPrefix>("\"has space\"").is_err());
    }
}
