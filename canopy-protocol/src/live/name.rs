//! Validated LiveObject name scoped within a plugin instance.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// Validated plugin-defined LiveObject name of 1–128 characters with no control characters
/// or leading/trailing whitespace.
#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LiveObjectName(String);

impl LiveObjectName {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidLiveObjectName> {
        let value = value.into();

        if value.is_empty()
            || value.len() > 128
            || value.trim() != value
            || value.chars().any(char::is_control)
        {
            return Err(InvalidLiveObjectName);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for LiveObjectName {
    type Err = InvalidLiveObjectName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for LiveObjectName {
    type Error = InvalidLiveObjectName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<LiveObjectName> for String {
    fn from(value: LiveObjectName) -> Self {
        value.0
    }
}

impl fmt::Display for LiveObjectName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid live object name: expected 1–128 characters with no control characters or leading/trailing whitespace"
)]
pub struct InvalidLiveObjectName;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_object_name_validates_names() {
        for valid in ["main", "doc:primary", "board/1", "slide_2", "notes.v1"] {
            let name = LiveObjectName::new(valid).unwrap();

            assert_eq!(name.as_str(), valid);
            assert_eq!(valid.parse::<LiveObjectName>().unwrap(), name);
        }

        for invalid in [
            "",
            " ",
            " main",
            "main ",
            "main\nnext",
            "main\t1",
            &"a".repeat(129),
        ] {
            assert_eq!(LiveObjectName::new(invalid), Err(InvalidLiveObjectName));
        }
    }
}
