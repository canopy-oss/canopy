use std::{borrow::Cow, fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Validation error returned when parsing a [`Registry`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidRegistry {
    #[error(
        "registry host must not be empty or contain path, credential, or whitespace characters"
    )]
    InvalidHost,
    #[error("registry scheme must be http or https")]
    UnsupportedScheme,
}

/// Validated OCI plugin registry endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Registry {
    host: Cow<'static, str>,
    plain_http: bool,
}

impl Registry {
    /// Creates a [`Registry`] from a prevalidated static host string without runtime checks.
    pub const fn new_unchecked(host: &'static str, plain_http: bool) -> Self {
        Self {
            host: Cow::Borrowed(host),
            plain_http,
        }
    }

    /// Parses a registry endpoint from `"host"`, `"https://host"`, or `"http://host"`.
    pub fn parse(value: &str) -> Result<Self, InvalidRegistry> {
        let (plain_http, host) = if let Some(host) = value.strip_prefix("http://") {
            (true, host)
        } else if let Some(host) = value.strip_prefix("https://") {
            (false, host)
        } else if value.contains("://") {
            return Err(InvalidRegistry::UnsupportedScheme);
        } else {
            (false, value)
        };

        Self::from_parts(host.to_owned(), plain_http)
    }

    /// Constructs a validated registry from an explicit host and `plain_http` flag.
    pub fn from_parts(host: String, plain_http: bool) -> Result<Self, InvalidRegistry> {
        if host.is_empty()
            || host.contains(['/', '@', '?', '#'])
            || host.chars().any(char::is_whitespace)
        {
            return Err(InvalidRegistry::InvalidHost);
        }

        Ok(Self {
            host: Cow::Owned(host),
            plain_http,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn plain_http(&self) -> bool {
        self.plain_http
    }
}

impl FromStr for Registry {
    type Err = InvalidRegistry;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl fmt::Display for Registry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.plain_http {
            write!(f, "http://{}", self.host)
        } else {
            f.write_str(&self.host)
        }
    }
}

impl Serialize for Registry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RegistryWire {
    Url(String),
    Table {
        host: String,
        #[serde(default)]
        plain_http: bool,
    },
}

impl<'de> Deserialize<'de> for Registry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match RegistryWire::deserialize(deserializer)? {
            RegistryWire::Url(raw) => Self::parse(&raw).map_err(serde::de::Error::custom),
            RegistryWire::Table { host, plain_http } => {
                Self::from_parts(host, plain_http).map_err(serde::de::Error::custom)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_string_and_table_forms() {
        let ghcr: Registry = "ghcr.io".parse().unwrap();

        assert_eq!(ghcr.host(), "ghcr.io");
        assert!(!ghcr.plain_http());
        assert_eq!(ghcr.to_string(), "ghcr.io");

        let explicit_https: Registry = "https://ghcr.io".parse().unwrap();

        assert_eq!(explicit_https, ghcr);

        let local: Registry = "http://127.0.0.1:5000".parse().unwrap();

        assert_eq!(local.host(), "127.0.0.1:5000");
        assert!(local.plain_http());
        assert_eq!(local.to_string(), "http://127.0.0.1:5000");

        let from_table: Registry =
            serde_json::from_str(r#"{"host":"127.0.0.1:5000","plain_http":true}"#).unwrap();

        assert_eq!(from_table, local);

        const CONST_GHCR: Registry = Registry::new_unchecked("ghcr.io", false);

        assert_eq!(CONST_GHCR, ghcr);
    }

    #[test]
    fn rejects_invalid_hosts_and_schemes() {
        for invalid in [
            "",
            "invalid/host",
            "user@ghcr.io",
            "ghcr.io?foo",
            "ghcr.io#frag",
            "ghcr io",
            "http://",
        ] {
            assert_eq!(
                invalid.parse::<Registry>(),
                Err(InvalidRegistry::InvalidHost),
                "{invalid}"
            );
        }

        assert_eq!(
            "ftp://ghcr.io".parse::<Registry>(),
            Err(InvalidRegistry::UnsupportedScheme)
        );
    }
}
