use std::str::FromStr;

/// Validated bearer access token.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct AccessToken(String);

impl std::fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccessToken([REDACTED])")
    }
}

/// Error returned when parsing an [`AccessToken`].
#[derive(Debug, thiserror::Error)]
#[error("invalid bearer access token")]
pub struct InvalidAccessToken;

impl AccessToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn bearer_header_value(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl TryFrom<String> for AccessToken {
    type Error = InvalidAccessToken;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(InvalidAccessToken);
        }

        Ok(Self(value))
    }
}

impl FromStr for AccessToken {
    type Err = InvalidAccessToken;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bearer_header_value() {
        let token = "a.b_c-1+/==".parse::<AccessToken>().unwrap();

        assert_eq!(token.bearer_header_value(), "Bearer a.b_c-1+/==");
    }

    #[test]
    fn rejects_invalid_tokens_including_stored_credentials() {
        for value in ["", " ", "a b", "secret\n", "a\0b", "é"] {
            assert!(value.parse::<AccessToken>().is_err());

            let json = serde_json::to_string(value).unwrap();

            assert!(serde_json::from_str::<AccessToken>(&json).is_err());
        }
    }
}
