use std::str::FromStr;

use serde::{Deserialize, Serialize};

const MAX_LEN: usize = 128;

/// Validated display name for an inbound webhook.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WebhookName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid webhook name")]
pub struct InvalidWebhookName;

impl TryFrom<String> for WebhookName {
    type Error = InvalidWebhookName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let trimmed = value.trim();

        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_LEN
            || trimmed.chars().any(char::is_control)
        {
            return Err(InvalidWebhookName);
        }

        Ok(Self(trimmed.to_owned()))
    }
}

impl FromStr for WebhookName {
    type Err = InvalidWebhookName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl AsRef<str> for WebhookName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for WebhookName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<WebhookName> for String {
    fn from(value: WebhookName) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_and_accepts_valid_names() {
        let name: WebhookName = "  GitHub Deploy Hook  ".parse().unwrap();

        assert_eq!(name.as_ref(), "GitHub Deploy Hook");
        assert_eq!(String::from(name), "GitHub Deploy Hook");
        assert!(WebhookName::try_from("a".repeat(MAX_LEN)).is_ok());
    }

    #[test]
    fn rejects_empty_oversized_or_control_names() {
        for invalid in ["", "   ", "\t\n", "bad\nname", "bad\0name"] {
            assert_eq!(invalid.parse::<WebhookName>(), Err(InvalidWebhookName));
        }

        assert_eq!(
            WebhookName::try_from("a".repeat(MAX_LEN + 1)),
            Err(InvalidWebhookName)
        );
    }
}
