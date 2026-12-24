use std::str::FromStr;

/// Normalized HTTPS server origin (or HTTP loopback origin).
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String")]
pub struct ServerOrigin(String);

impl ServerOrigin {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the event WebSocket URL (`ws(s)://{host}/api/events`) for this server origin.
    pub fn events_websocket_url(&self) -> url::Url {
        let mut url = url::Url::parse(&self.0).expect("validated ServerOrigin URL");

        let ws_scheme = match url.scheme() {
            "https" => "wss",
            "http" => "ws",
            scheme => unreachable!("validated ServerOrigin scheme '{scheme}'"),
        };

        url.set_scheme(ws_scheme).expect("valid WebSocket scheme");
        url.set_path("/api/events");

        url
    }

    /// Returns the LiveObject binary WebSocket URL (`ws(s)://{host}/api/live/{id}/ws`).
    pub fn live_websocket_url(&self, object_id: canopy_protocol::LiveObjectId) -> url::Url {
        let mut url = self.events_websocket_url();
        url.set_path(&format!("/api/live/{object_id}/ws"));

        url
    }
}

impl TryFrom<String> for ServerOrigin {
    type Error = InvalidServerOrigin;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl FromStr for ServerOrigin {
    type Err = InvalidServerOrigin;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let url = url::Url::parse(value).map_err(|_| InvalidServerOrigin)?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));

        if !(url.scheme() == "https" || (local && url.scheme() == "http"))
            || !url.has_host()
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(InvalidServerOrigin);
        }

        Ok(Self(url.origin().ascii_serialization()))
    }
}

/// Error returned when parsing a [`ServerOrigin`].
#[derive(thiserror::Error, Debug)]
#[error("expected an HTTPS server origin or HTTP loopback origin")]
pub struct InvalidServerOrigin;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_origins_and_rejects_unsafe_servers() {
        assert_eq!(
            "https://EXAMPLE.com:443/"
                .parse::<ServerOrigin>()
                .unwrap()
                .as_str(),
            "https://example.com",
        );

        assert!("http://localhost:3000".parse::<ServerOrigin>().is_ok());

        for origin in [
            "http://example.com",
            "https://user@host",
            "https://example.com/api",
            "https://host?x",
        ] {
            assert!(origin.parse::<ServerOrigin>().is_err());
        }
    }
}
