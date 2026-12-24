//! Validated LiveObject document kind identifier.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// Validated plugin-defined document kind tag of 1–128 ASCII characters.
/// Starts with a lowercase ASCII letter or digit and may contain lowercase letters,
/// digits, dots, hyphens, and underscores.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LiveObjectKind(String);

impl LiveObjectKind {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidLiveObjectKind> {
        let value = value.into();

        if value.is_empty()
            || value.len() > 128
            || !value.bytes().enumerate().all(|(index, byte)| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || (index > 0 && matches!(byte, b'.' | b'-' | b'_'))
            })
        {
            return Err(InvalidLiveObjectKind);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for LiveObjectKind {
    type Err = InvalidLiveObjectKind;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for LiveObjectKind {
    type Error = InvalidLiveObjectKind;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<LiveObjectKind> for String {
    fn from(value: LiveObjectKind) -> Self {
        value.0
    }
}

impl fmt::Display for LiveObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid live object kind: expected 1–128 ASCII characters starting with a lowercase letter or digit, followed by lowercase letters, digits, dots, hyphens, or underscores"
)]
pub struct InvalidLiveObjectKind;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_object_kind_validates_tags() {
        for valid in ["doc.v1", "whiteboard-2", "slides_v1", "a", "0"] {
            let kind = LiveObjectKind::new(valid).unwrap();

            assert_eq!(kind.as_str(), valid);
            assert_eq!(valid.parse::<LiveObjectKind>().unwrap(), kind);
        }

        for invalid in [
            "",
            ".doc",
            "-doc",
            "_doc",
            "Doc.v1",
            "doc/v1",
            "doc v1",
            &"a".repeat(129),
        ] {
            assert_eq!(LiveObjectKind::new(invalid), Err(InvalidLiveObjectKind));
        }
    }
}
