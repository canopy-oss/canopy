use std::{fmt, str::FromStr};

use openidconnect::url::Url;

use super::OAuthError;

/// Canonical RFC 8707 OAuth target resource URI without trailing slash, query, or fragment.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResourceUri(String);

impl ResourceUri {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ResourceUri {
    type Error = OAuthError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl FromStr for ResourceUri {
    type Err = OAuthError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().trim_end_matches('/');
        let url = Url::parse(normalized).map_err(|_| OAuthError::InvalidResource)?;

        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(OAuthError::InvalidResource);
        }

        Ok(Self(normalized.to_owned()))
    }
}

impl fmt::Display for ResourceUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_whitespace_and_trailing_slashes() {
        let a: ResourceUri = " https://canopy.example.com/mcp/ ".parse().unwrap();
        let b: ResourceUri = "https://canopy.example.com/mcp".parse().unwrap();

        assert_eq!(a, b);
        assert_eq!(a.as_str(), "https://canopy.example.com/mcp");
    }

    #[test]
    fn rejects_invalid_schemes_fragments_and_userinfo() {
        for invalid in [
            "",
            "not-a-uri",
            "ftp://canopy.example.com/mcp",
            "https://canopy.example.com/mcp#section",
            "https://user@canopy.example.com/mcp",
        ] {
            assert!(
                matches!(
                    invalid.parse::<ResourceUri>(),
                    Err(OAuthError::InvalidResource)
                ),
                "{invalid:?}"
            );
        }
    }
}
