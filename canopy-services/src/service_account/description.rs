use std::str::FromStr;

use serde::{Deserialize, Serialize};

const MAX_LEN: usize = 512;

/// Validated description for a service account.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServiceAccountDescription(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid service account description")]
pub struct InvalidServiceAccountDescription;

impl TryFrom<String> for ServiceAccountDescription {
    type Error = InvalidServiceAccountDescription;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let trimmed = value.trim();

        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_LEN
            || trimmed.chars().any(char::is_control)
        {
            return Err(InvalidServiceAccountDescription);
        }

        Ok(Self(trimmed.to_owned()))
    }
}

impl FromStr for ServiceAccountDescription {
    type Err = InvalidServiceAccountDescription;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl AsRef<str> for ServiceAccountDescription {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ServiceAccountDescription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<ServiceAccountDescription> for String {
    fn from(value: ServiceAccountDescription) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_and_accepts_valid_descriptions() {
        let description: ServiceAccountDescription =
            "  CI deployment automation  ".parse().unwrap();

        assert_eq!(description.as_ref(), "CI deployment automation");
        assert_eq!(String::from(description), "CI deployment automation");
        assert!(ServiceAccountDescription::try_from("a".repeat(MAX_LEN)).is_ok());
    }

    #[test]
    fn rejects_empty_oversized_or_control_descriptions() {
        for invalid in ["", "   ", "\t\n", "bad\ndesc", "bad\0desc"] {
            assert_eq!(
                invalid.parse::<ServiceAccountDescription>(),
                Err(InvalidServiceAccountDescription)
            );
        }

        assert_eq!(
            ServiceAccountDescription::try_from("a".repeat(MAX_LEN + 1)),
            Err(InvalidServiceAccountDescription)
        );
    }
}
