use std::str::FromStr;

use reqwest::header::HeaderValue;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct AccessToken(String);

#[derive(Debug, thiserror::Error)]
#[error("invalid bearer access token")]
pub struct InvalidAccessToken;

impl AccessToken {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }

    pub(super) fn authorization(&self) -> Result<HeaderValue, InvalidAccessToken> {
        let mut value =
            HeaderValue::from_str(&format!("Bearer {}", self.0)).map_err(|_| InvalidAccessToken)?;

        value.set_sensitive(true);

        Ok(value)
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
    fn bearer_header_is_sensitive() {
        let token = "a.b_c-1+/==".parse::<AccessToken>().unwrap();
        let header = token.authorization().unwrap();

        assert_eq!(header, "Bearer a.b_c-1+/==");
        assert!(header.is_sensitive());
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
