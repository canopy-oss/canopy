use std::{fmt, str::FromStr};

use openidconnect::url::Url;

use super::OAuthError;

/// Validated OAuth 2.1 redirect URI (HTTPS or literal loopback HTTP without fragment or userinfo).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RedirectUri(Url);

impl RedirectUri {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn is_loopback(&self) -> bool {
        matches!(self.0.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
    }

    /// Returns the host with explicit port when present.
    pub fn host_display(&self) -> String {
        let host = self.0.host_str().unwrap_or_default();

        match self.0.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        }
    }

    /// Checks whether this redirect URI matches `registered`, permitting ephemeral ports
    /// for RFC 8252 loopback URIs (`http://127.0.0.1` and `http://[::1]`).
    pub fn matches_registered(&self, registered: &Self) -> bool {
        if self.0.as_str() == registered.0.as_str() {
            return true;
        }

        if self.0.scheme() != "http" || registered.0.scheme() != "http" {
            return false;
        }

        let loopback_match = matches!(
            (self.0.host_str(), registered.0.host_str()),
            (Some("127.0.0.1"), Some("127.0.0.1")) | (Some("[::1]"), Some("[::1]"))
        );

        loopback_match
            && self.0.path() == registered.0.path()
            && self.0.query() == registered.0.query()
            && self.0.fragment().is_none()
            && registered.0.fragment().is_none()
    }

    /// Appends `params` and optional `state` as query parameters on a clone of this URI.
    pub fn with_query_params(&self, params: &[(&str, &str)], state: Option<&str>) -> String {
        let mut url = self.0.clone();

        {
            let mut query = url.query_pairs_mut();

            for (key, value) in params {
                query.append_pair(key, value);
            }

            if let Some(state) = state {
                query.append_pair("state", state);
            }
        }

        url.into()
    }
}

impl TryFrom<String> for RedirectUri {
    type Error = OAuthError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl FromStr for RedirectUri {
    type Err = OAuthError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let url = Url::parse(value).map_err(|_| OAuthError::InvalidRedirectUri)?;

        // Reject fragments and userinfo components.
        if url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
            return Err(OAuthError::InvalidRedirectUri);
        }

        // Allow HTTPS with a host, or HTTP only for literal loopback hosts.
        let allowed = match url.scheme() {
            "https" => url.host_str().is_some(),
            "http" => matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
            _ => false,
        };

        if !allowed {
            return Err(OAuthError::InvalidRedirectUri);
        }

        Ok(Self(url))
    }
}

impl fmt::Display for RedirectUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_and_loopback_http_and_rejects_unsafe_uris() {
        let https: RedirectUri = "https://app.example.com/callback".parse().unwrap();

        assert!(!https.is_loopback());
        assert_eq!(https.host_display(), "app.example.com");

        let loopback: RedirectUri = "http://127.0.0.1:43210/callback".parse().unwrap();

        assert!(loopback.is_loopback());
        assert_eq!(loopback.host_display(), "127.0.0.1:43210");

        for invalid in [
            "",
            "http://app.example.com/callback",
            "https://app.example.com/callback#frag",
            "https://user:pass@app.example.com/callback",
            "javascript:alert(1)",
        ] {
            assert!(
                matches!(
                    invalid.parse::<RedirectUri>(),
                    Err(OAuthError::InvalidRedirectUri)
                ),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn matches_registered_allows_ephemeral_ports_only_for_numeric_loopback() {
        let registered_v4: RedirectUri = "http://127.0.0.1/callback".parse().unwrap();
        let requested_v4: RedirectUri = "http://127.0.0.1:54321/callback".parse().unwrap();
        let wrong_path_v4: RedirectUri = "http://127.0.0.1:54321/other".parse().unwrap();

        assert!(requested_v4.matches_registered(&registered_v4));
        assert!(!wrong_path_v4.matches_registered(&registered_v4));

        let registered_v6: RedirectUri = "http://[::1]/callback".parse().unwrap();
        let requested_v6: RedirectUri = "http://[::1]:54321/callback".parse().unwrap();

        assert!(requested_v6.matches_registered(&registered_v6));

        let registered_https: RedirectUri = "https://client.example.com/callback".parse().unwrap();
        let different_port_https: RedirectUri =
            "https://client.example.com:8443/callback".parse().unwrap();

        assert!(registered_https.matches_registered(&registered_https));
        assert!(!different_port_https.matches_registered(&registered_https));
    }

    #[test]
    fn appends_query_params_and_optional_state() {
        let uri: RedirectUri = "http://127.0.0.1:5000/callback?existing=1".parse().unwrap();

        let location = uri.with_query_params(
            &[("code", "abc"), ("iss", "https://canopy.example")],
            Some("st-1"),
        );

        assert_eq!(
            location,
            "http://127.0.0.1:5000/callback?existing=1&code=abc&iss=https%3A%2F%2Fcanopy.example&state=st-1"
        );
    }
}
