use std::str::FromStr;

use serde::{Deserialize, Serialize};

const MAX_LEN: usize = 128;

/// Validated display name for an API token.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ApiTokenName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid API token name")]
pub struct InvalidApiTokenName;

impl TryFrom<String> for ApiTokenName {
    type Error = InvalidApiTokenName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let trimmed = value.trim();

        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_LEN
            || trimmed.chars().any(char::is_control)
        {
            return Err(InvalidApiTokenName);
        }

        Ok(Self(trimmed.to_owned()))
    }
}

impl FromStr for ApiTokenName {
    type Err = InvalidApiTokenName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl AsRef<str> for ApiTokenName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ApiTokenName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<ApiTokenName> for String {
    fn from(value: ApiTokenName) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_and_accepts_valid_names() {
        let name: ApiTokenName = "  ci-deploy token  ".parse().unwrap();

        assert_eq!(name.as_ref(), "ci-deploy token");
        assert_eq!(String::from(name), "ci-deploy token");
        assert!(ApiTokenName::try_from("a".repeat(MAX_LEN)).is_ok());
    }

    #[test]
    fn rejects_empty_oversized_or_control_names() {
        for invalid in ["", "   ", "\t\n", "bad\nname", "bad\0name"] {
            assert_eq!(invalid.parse::<ApiTokenName>(), Err(InvalidApiTokenName));
        }

        assert_eq!(
            ApiTokenName::try_from("a".repeat(MAX_LEN + 1)),
            Err(InvalidApiTokenName)
        );
    }
}
