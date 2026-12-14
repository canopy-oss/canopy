use std::{fmt, str::FromStr};

use openidconnect::url::Url;

use super::OAuthError;

/// Validated OAuth Client ID Metadata Document (CIMD) URL.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClientIdUrl(Url);

impl ClientIdUrl {
    /// Parses a CIMD URL, optionally allowing `http://` for literal loopback hosts in development.
    pub fn parse_with_loopback(
        value: &str,
        allow_insecure_loopback: bool,
    ) -> Result<Self, OAuthError> {
        // Reject raw dot-segments (including percent-encoded forms) before URL normalization.
        let raw_path = value
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(value)
            .split_once('/')
            .map(|(_, path)| path)
            .unwrap_or_default()
            .split(['?', '#'])
            .next()
            .unwrap_or_default();

        let has_dot_segment = raw_path.split('/').any(|segment| {
            matches!(
                segment.to_ascii_lowercase().as_str(),
                "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e."
            )
        });

        if has_dot_segment {
            return Err(OAuthError::InvalidClientId);
        }

        let url = Url::parse(value).map_err(|_| OAuthError::InvalidClientId)?;

        // Require HTTPS, or HTTP on a literal loopback host when development loopback is enabled.
        let scheme_ok = match url.scheme() {
            "https" => true,
            "http" => {
                allow_insecure_loopback
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            }
            _ => false,
        };

        // Require a host and non-root path, and reject userinfo and fragments.
        if !scheme_ok
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.path().is_empty()
            || url.path() == "/"
            || url.host_str().is_none()
        {
            return Err(OAuthError::InvalidClientId);
        }

        Ok(Self(url))
    }

    pub fn url(&self) -> &Url {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }

    /// Returns the host with explicit port when non-default.
    pub fn host_display(&self) -> String {
        let host = self.host();

        match self.0.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        }
    }
}

impl TryFrom<String> for ClientIdUrl {
    type Error = OAuthError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse_with_loopback(&value, false)
    }
}

impl FromStr for ClientIdUrl {
    type Err = OAuthError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse_with_loopback(value, false)
    }
}

impl fmt::Display for ClientIdUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_https_cimd_urls_and_extracts_host() {
        let url: ClientIdUrl = "https://client.example.com/oauth/client.json"
            .parse()
            .unwrap();

        assert_eq!(url.as_str(), "https://client.example.com/oauth/client.json");
        assert_eq!(url.host(), "client.example.com");
        assert_eq!(url.host_display(), "client.example.com");

        let with_port =
            ClientIdUrl::try_from("https://client.example.com:8443/oauth/client.json".to_owned())
                .unwrap();

        assert_eq!(with_port.host_display(), "client.example.com:8443");
    }

    #[test]
    fn rejects_non_https_root_paths_dot_segments_userinfo_and_fragments() {
        for invalid in [
            "",
            "not-a-url",
            "http://client.example.com/oauth/client.json",
            "http://localhost:8080/client.json",
            "https://client.example.com/",
            "https://client.example.com",
            "https://client.example.com/../secret.json",
            "https://client.example.com/./client.json",
            "https://client.example.com/oauth/%2e%2e/secret.json",
            "https://user:pass@client.example.com/client.json",
            "https://client.example.com/client.json#frag",
        ] {
            assert!(
                matches!(
                    invalid.parse::<ClientIdUrl>(),
                    Err(OAuthError::InvalidClientId)
                ),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn loopback_http_requires_explicit_development_opt_in() {
        assert!(
            ClientIdUrl::parse_with_loopback("http://127.0.0.1:8080/client.json", true).is_ok()
        );

        assert!(
            ClientIdUrl::parse_with_loopback("http://client.example.com/client.json", true)
                .is_err()
        );
    }
}
