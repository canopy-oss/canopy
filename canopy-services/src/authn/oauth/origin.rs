use std::{borrow::Cow, fmt, net::IpAddr, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use url::Url;

/// Validation error returned when parsing a [`PublicOrigin`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PublicOriginError {
    #[error("invalid public origin URL")]
    InvalidFormat,
    #[error("public origin must use http or https")]
    UnsupportedScheme,
    #[error("public origin requires a host")]
    MissingHost,
    #[error("public origin must not contain credentials")]
    UnexpectedCredentials,
    #[error("public origin must not contain a path, query, or fragment")]
    UnexpectedPathOrQuery,
}

/// Validated, normalized HTTP(S) origin (`scheme://host[:port]`) with no path, query, fragment, or credentials.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PublicOrigin(Cow<'static, str>);

impl PublicOrigin {
    /// Creates a [`PublicOrigin`] from a prevalidated, normalized static origin string without runtime checks.
    pub const fn new_unchecked(value: &'static str) -> Self {
        Self(Cow::Borrowed(value))
    }

    /// Parses and normalizes an HTTP(S) origin string.
    pub fn parse(value: &str) -> Result<Self, PublicOriginError> {
        let trimmed = value.trim_end_matches('/');

        if trimmed.is_empty() {
            return Err(PublicOriginError::InvalidFormat);
        }

        if trimmed.contains(['?', '#']) {
            return Err(PublicOriginError::UnexpectedPathOrQuery);
        }

        let url = Url::parse(trimmed).map_err(|_| PublicOriginError::InvalidFormat)?;

        if !matches!(url.scheme(), "http" | "https") {
            return Err(PublicOriginError::UnsupportedScheme);
        }

        if !url.username().is_empty() || url.password().is_some() {
            return Err(PublicOriginError::UnexpectedCredentials);
        }

        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            return Err(PublicOriginError::UnexpectedPathOrQuery);
        }

        if url.host().is_none() {
            return Err(PublicOriginError::MissingHost);
        }

        Ok(Self(Cow::Owned(
            url.as_str().trim_end_matches('/').to_owned(),
        )))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn scheme(&self) -> &str {
        self.0.split_once("://").map_or("", |(scheme, _)| scheme)
    }

    pub fn is_https(&self) -> bool {
        self.scheme() == "https"
    }

    pub fn is_loopback(&self) -> bool {
        let host = self.host();

        if host.eq_ignore_ascii_case("localhost") {
            return true;
        }

        let bare = host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .unwrap_or(host);

        IpAddr::from_str(bare).is_ok_and(|addr| addr.is_loopback())
    }

    pub fn host(&self) -> &str {
        let authority = self.authority();

        if let Some(end) = authority
            .starts_with('[')
            .then(|| authority.find(']'))
            .flatten()
        {
            &authority[..=end]
        } else {
            authority
                .split_once(':')
                .map_or(authority, |(host, _)| host)
        }
    }

    pub fn authority(&self) -> &str {
        self.0
            .split_once("://")
            .map_or("", |(_, authority)| authority)
    }

    /// Appends a root-relative path to this origin (e.g. `"/mcp"` -> `"https://canopy.example/mcp"`).
    pub fn join_path(&self, path: &str) -> String {
        let normalized = path.trim_start_matches('/');

        if normalized.is_empty() {
            self.as_str().to_owned()
        } else {
            format!("{}/{normalized}", self.as_str())
        }
    }

    /// Returns whether a raw `Origin` HTTP header value matches this origin.
    pub fn matches_origin_header(&self, header_value: &str) -> bool {
        if header_value.ends_with('/') {
            return false;
        }

        Self::parse(header_value).is_ok_and(|parsed| parsed == *self)
    }
}

impl FromStr for PublicOrigin {
    type Err = PublicOriginError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl TryFrom<String> for PublicOrigin {
    type Error = PublicOriginError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl TryFrom<&str> for PublicOrigin {
    type Error = PublicOriginError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl AsRef<str> for PublicOrigin {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for PublicOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for PublicOrigin {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PublicOrigin {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;

        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes_valid_origins() {
        let origin: PublicOrigin = "HTTPS://Canopy.Example/".parse().unwrap();

        assert_eq!(origin.as_str(), "https://canopy.example");
        assert_eq!(origin.scheme(), "https");
        assert_eq!(origin.host(), "canopy.example");
        assert_eq!(origin.authority(), "canopy.example");
        assert!(origin.is_https());
        assert!(!origin.is_loopback());
        assert_eq!(origin.join_path("/mcp"), "https://canopy.example/mcp");
        assert_eq!(origin.join_path("mcp"), "https://canopy.example/mcp");

        let default_port: PublicOrigin = "https://canopy.example:443".parse().unwrap();

        assert_eq!(default_port, origin);

        let custom_port: PublicOrigin = "https://canopy.example:8443/".parse().unwrap();

        assert_eq!(custom_port.as_str(), "https://canopy.example:8443");
        assert_eq!(custom_port.host(), "canopy.example");
        assert_eq!(custom_port.authority(), "canopy.example:8443");
    }

    #[test]
    fn identifies_loopback_origins() {
        for raw in [
            "http://localhost:3000",
            "http://127.0.0.1:8080",
            "http://[::1]:3000",
            "https://localhost",
        ] {
            let origin: PublicOrigin = raw.parse().unwrap();

            assert!(origin.is_loopback(), "{raw}");
            assert_eq!(origin.as_str(), raw);
        }

        let non_loopback: PublicOrigin = "https://canopy.example".parse().unwrap();

        assert!(!non_loopback.is_loopback());
    }

    #[test]
    fn rejects_invalid_origins_with_specific_errors() {
        assert_eq!(
            PublicOrigin::parse(""),
            Err(PublicOriginError::InvalidFormat)
        );
        assert_eq!(
            PublicOrigin::parse("null"),
            Err(PublicOriginError::InvalidFormat)
        );
        assert_eq!(
            PublicOrigin::parse("/relative"),
            Err(PublicOriginError::InvalidFormat)
        );
        assert_eq!(
            PublicOrigin::parse("ftp://localhost"),
            Err(PublicOriginError::UnsupportedScheme)
        );
        assert_eq!(
            PublicOrigin::parse("http://user@localhost"),
            Err(PublicOriginError::UnexpectedCredentials)
        );
        assert_eq!(
            PublicOrigin::parse("https://user:pass@canopy.example"),
            Err(PublicOriginError::UnexpectedCredentials)
        );
        assert_eq!(
            PublicOrigin::parse("https://localhost/path"),
            Err(PublicOriginError::UnexpectedPathOrQuery)
        );
        assert_eq!(
            PublicOrigin::parse("https://localhost?query"),
            Err(PublicOriginError::UnexpectedPathOrQuery)
        );
        assert_eq!(
            PublicOrigin::parse("https://localhost/#fragment"),
            Err(PublicOriginError::UnexpectedPathOrQuery)
        );
    }

    #[test]
    fn new_unchecked_matches_parsed_origin() {
        const ORIGIN: PublicOrigin = PublicOrigin::new_unchecked("https://localhost:3000");

        assert_eq!(
            ORIGIN,
            PublicOrigin::parse("https://localhost:3000").unwrap()
        );
        assert_eq!(ORIGIN.scheme(), "https");
        assert_eq!(ORIGIN.host(), "localhost");
        assert_eq!(ORIGIN.authority(), "localhost:3000");
        assert!(ORIGIN.is_https());
        assert!(ORIGIN.is_loopback());
    }

    #[test]
    fn matches_origin_header_case_insensitively_and_rejects_trailing_slash() {
        let origin: PublicOrigin = "https://canopy.example".parse().unwrap();

        assert!(origin.matches_origin_header("https://canopy.example"));
        assert!(origin.matches_origin_header("HTTPS://CANOPY.EXAMPLE"));
        assert!(!origin.matches_origin_header("https://canopy.example/"));
        assert!(!origin.matches_origin_header("https://canopy.example:8443"));
        assert!(!origin.matches_origin_header("https://evil.example"));
        assert!(!origin.matches_origin_header("null"));
    }
}
