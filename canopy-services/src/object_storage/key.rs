use std::{borrow::Cow, fmt, str::FromStr};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid object key")]
pub struct InvalidObjectKey;

/// Validated slash-separated relative key for [`super::ObjectStorage`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ObjectKey(Cow<'static, str>);

impl ObjectKey {
    /// Creates an [`ObjectKey`] from a static string without validation.
    pub const fn new_unchecked(value: &'static str) -> Self {
        Self(Cow::Borrowed(value))
    }

    /// Creates an [`ObjectKey`] from an owned string without validation.
    pub(crate) fn from_owned_unchecked(value: String) -> Self {
        Self(Cow::Owned(value))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_ref()
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }

    /// Joins `segment` onto this key after validating it as a single path segment.
    pub fn join_segment(&self, segment: &str) -> Result<Self, InvalidObjectKey> {
        if !is_valid_segment(segment) {
            return Err(InvalidObjectKey);
        }

        Ok(Self(Cow::Owned(format!("{}/{segment}", self.0))))
    }

    /// Joins another validated key beneath this key.
    pub fn join(&self, other: &Self) -> Self {
        Self(Cow::Owned(format!("{}/{}", self.0, other.0)))
    }
}

impl TryFrom<String> for ObjectKey {
    type Error = InvalidObjectKey;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let trimmed = value.trim_matches('/');

        if trimmed.is_empty() || trimmed != value {
            return Err(InvalidObjectKey);
        }

        if !trimmed.split('/').all(is_valid_segment) {
            return Err(InvalidObjectKey);
        }

        Ok(Self(Cow::Owned(value)))
    }
}

impl FromStr for ObjectKey {
    type Err = InvalidObjectKey;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl AsRef<str> for ObjectKey {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

impl fmt::Display for ObjectKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0.as_ref())
    }
}

impl From<ObjectKey> for String {
    fn from(key: ObjectKey) -> Self {
        key.0.into_owned()
    }
}

fn is_valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains(['/', '\\'])
        && !segment.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_joins_valid_keys() {
        let prefix: ObjectKey = "user-profiles".parse().unwrap();
        let joined = prefix
            .join_segment("tenant-1")
            .unwrap()
            .join_segment("user-2")
            .unwrap();

        assert_eq!(joined.as_str(), "user-profiles/tenant-1/user-2");
        assert_eq!(
            joined.segments().collect::<Vec<_>>(),
            vec!["user-profiles", "tenant-1", "user-2"]
        );
    }

    #[test]
    fn rejects_empty_traversal_and_malformed_keys() {
        for invalid in [
            "",
            "/",
            "/leading",
            "trailing/",
            "double//slash",
            ".",
            "..",
            "a/../b",
            "a/./b",
            "a\\b",
            "a\0b",
        ] {
            assert_eq!(
                invalid.parse::<ObjectKey>(),
                Err(InvalidObjectKey),
                "{invalid}"
            );
        }

        let prefix: ObjectKey = "user-profiles".parse().unwrap();

        for invalid_segment in ["", ".", "..", "a/b", "a\\b", "bad\nseg"] {
            assert_eq!(
                prefix.join_segment(invalid_segment),
                Err(InvalidObjectKey),
                "{invalid_segment}"
            );
        }
    }

    #[test]
    fn serde_validates_keys() {
        let key: ObjectKey = serde_json::from_str("\"prod/avatars\"").unwrap();

        assert_eq!(serde_json::to_string(&key).unwrap(), "\"prod/avatars\"");
        assert!(serde_json::from_str::<ObjectKey>("\"../escape\"").is_err());
    }
}
