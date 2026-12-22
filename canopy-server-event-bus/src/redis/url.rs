//! Validated Redis connection URL.

use std::{fmt, str::FromStr};

use redis::{ConnectionInfo, IntoConnectionInfo, ProtocolVersion};
use serde::{Deserialize, Serialize};

/// Rejection error returned when parsing a [`RedisUrl`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidRedisUrl {
    #[error("redis url must use a redis://, rediss://, redis+unix://, or unix:// scheme")]
    UnsupportedScheme,
    #[error("invalid redis url: {0}")]
    Invalid(String),
}

/// Validated Redis connection URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RedisUrl(String);

impl RedisUrl {
    /// Parses and validates a Redis connection URL.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidRedisUrl> {
        let value = value.into();

        let supported_scheme = value.starts_with("redis://")
            || value.starts_with("rediss://")
            || value.starts_with("redis+unix://")
            || value.starts_with("unix://");

        if !supported_scheme {
            return Err(InvalidRedisUrl::UnsupportedScheme);
        }

        value
            .as_str()
            .into_connection_info()
            .map_err(|error| InvalidRedisUrl::Invalid(error.to_string()))?;

        Ok(Self(value))
    }

    /// Returns the URL as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Converts this URL into a RESP3 [`ConnectionInfo`].
    pub(crate) fn to_resp3_connection_info(&self) -> ConnectionInfo {
        let info = self
            .0
            .as_str()
            .into_connection_info()
            .expect("validated RedisUrl parses into ConnectionInfo");

        let settings = info
            .redis_settings()
            .clone()
            .set_protocol(ProtocolVersion::RESP3);

        info.set_redis_settings(settings)
    }
}

impl AsRef<str> for RedisUrl {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RedisUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for RedisUrl {
    type Err = InvalidRedisUrl;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for RedisUrl {
    type Error = InvalidRedisUrl;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for RedisUrl {
    type Error = InvalidRedisUrl;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<RedisUrl> for String {
    fn from(value: RedisUrl) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_redis_urls_and_enables_resp3() {
        for value in [
            "redis://127.0.0.1:6379",
            "redis://127.0.0.1:6379/0",
            "rediss://user:pass@redis.example:6380",
            "redis+unix:///tmp/redis.sock",
            "unix:///tmp/redis.sock",
        ] {
            let url: RedisUrl = value.parse().unwrap();

            assert_eq!(url.as_str(), value);
            assert_eq!(url.to_string(), value);

            assert_eq!(
                url.to_resp3_connection_info().redis_settings().protocol(),
                ProtocolVersion::RESP3
            );
        }
    }

    #[test]
    fn rejects_unsupported_schemes_and_malformed_urls() {
        for value in ["", "http://127.0.0.1:6379", "postgresql://localhost/db"] {
            assert_eq!(
                RedisUrl::new(value),
                Err(InvalidRedisUrl::UnsupportedScheme),
                "{value:?}"
            );
        }

        for value in ["redis://", "redis://:notaport"] {
            assert!(
                matches!(RedisUrl::new(value), Err(InvalidRedisUrl::Invalid(_))),
                "{value:?}"
            );
        }
    }

    #[test]
    fn serde_round_trips_and_rejects_invalid_urls() {
        let url: RedisUrl = serde_json::from_str("\"redis://127.0.0.1:6379\"").unwrap();

        assert_eq!(url.as_str(), "redis://127.0.0.1:6379");

        assert_eq!(
            serde_json::to_string(&url).unwrap(),
            "\"redis://127.0.0.1:6379\""
        );

        assert!(serde_json::from_str::<RedisUrl>("\"http://127.0.0.1:6379\"").is_err());
        assert!(serde_json::from_str::<RedisUrl>("\"redis://\"").is_err());
    }
}
