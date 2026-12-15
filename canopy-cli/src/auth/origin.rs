use std::str::FromStr;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct ServerOrigin(String);

impl ServerOrigin {
    pub fn as_str(&self) -> &str {
        &self.0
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
            "https://example.com"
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
