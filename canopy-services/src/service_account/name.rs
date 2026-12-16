use std::str::FromStr;

use serde::{Deserialize, Serialize};

const MAX_LEN: usize = 128;

/// Validated display name for a service account.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServiceAccountName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid service account name")]
pub struct InvalidServiceAccountName;

impl TryFrom<String> for ServiceAccountName {
    type Error = InvalidServiceAccountName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let trimmed = value.trim();

        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_LEN
            || trimmed.chars().any(char::is_control)
        {
            return Err(InvalidServiceAccountName);
        }

        Ok(Self(trimmed.to_owned()))
    }
}

impl FromStr for ServiceAccountName {
    type Err = InvalidServiceAccountName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl AsRef<str> for ServiceAccountName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ServiceAccountName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<ServiceAccountName> for String {
    fn from(value: ServiceAccountName) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_and_accepts_valid_names() {
        let name: ServiceAccountName = "  Build Bot  ".parse().unwrap();

        assert_eq!(name.as_ref(), "Build Bot");
        assert_eq!(String::from(name), "Build Bot");
        assert!(ServiceAccountName::try_from("a".repeat(MAX_LEN)).is_ok());
    }

    #[test]
    fn rejects_empty_oversized_or_control_names() {
        for invalid in ["", "   ", "\t\n", "bot\nname", "bot\0name"] {
            assert_eq!(
                invalid.parse::<ServiceAccountName>(),
                Err(InvalidServiceAccountName)
            );
        }

        assert_eq!(
            ServiceAccountName::try_from("a".repeat(MAX_LEN + 1)),
            Err(InvalidServiceAccountName)
        );
    }
}
