use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Maximum length in bytes of a validated [`IdempotencyKey`].
pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 255;

/// Validation error returned when constructing an [`IdempotencyKey`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidIdempotencyKey {
    #[error("idempotency key must not be empty")]
    Empty,
    #[error("idempotency key exceeds maximum length of {MAX_IDEMPOTENCY_KEY_LEN} bytes")]
    TooLong,
    #[error("idempotency key must contain only visible ASCII characters")]
    InvalidCharacters,
}

/// Validated client-supplied idempotency key (`1..=255` visible ASCII characters).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// Generates a new random UUIDv4 [`IdempotencyKey`].
    pub fn generate() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    /// Returns the raw key string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for IdempotencyKey {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<IdempotencyKey> for String {
    fn from(value: IdempotencyKey) -> Self {
        value.0
    }
}

impl TryFrom<String> for IdempotencyKey {
    type Error = InvalidIdempotencyKey;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        validate(&value)?;

        Ok(Self(value))
    }
}

impl TryFrom<&str> for IdempotencyKey {
    type Error = InvalidIdempotencyKey;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        validate(value)?;

        Ok(Self(value.to_owned()))
    }
}

impl FromStr for IdempotencyKey {
    type Err = InvalidIdempotencyKey;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_from(s)
    }
}

fn validate(value: &str) -> Result<(), InvalidIdempotencyKey> {
    if value.is_empty() {
        return Err(InvalidIdempotencyKey::Empty);
    }

    if value.len() > MAX_IDEMPOTENCY_KEY_LEN {
        return Err(InvalidIdempotencyKey::TooLong);
    }

    if !value.bytes().all(|byte| matches!(byte, 0x21..=0x7e)) {
        return Err(InvalidIdempotencyKey::InvalidCharacters);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_uuid_and_opaque_visible_ascii_keys() {
        let uuid_key = IdempotencyKey::generate().to_string();
        let parsed: IdempotencyKey = uuid_key.parse().unwrap();

        assert_eq!(parsed.as_str(), uuid_key);

        let opaque = IdempotencyKey::try_from("req_0196f8c0-abc:123/456").unwrap();

        assert_eq!(opaque.as_str(), "req_0196f8c0-abc:123/456");

        let max_len = "a".repeat(MAX_IDEMPOTENCY_KEY_LEN);

        assert_eq!(
            IdempotencyKey::try_from(max_len.as_str())
                .unwrap()
                .as_str()
                .len(),
            MAX_IDEMPOTENCY_KEY_LEN
        );
    }

    #[test]
    fn rejects_empty_oversized_and_invalid_character_keys() {
        assert_eq!(
            IdempotencyKey::try_from(""),
            Err(InvalidIdempotencyKey::Empty)
        );

        let too_long = "a".repeat(MAX_IDEMPOTENCY_KEY_LEN + 1);

        assert_eq!(
            IdempotencyKey::try_from(too_long),
            Err(InvalidIdempotencyKey::TooLong)
        );

        for invalid in ["has space", "line\nbreak", "tab\there", "café", "\x7f"] {
            assert_eq!(
                IdempotencyKey::try_from(invalid),
                Err(InvalidIdempotencyKey::InvalidCharacters),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn generates_random_uuid_v4_keys() {
        let generated = IdempotencyKey::generate();
        let parsed = Uuid::parse_str(generated.as_str()).unwrap();

        assert_eq!(parsed.get_version(), Some(uuid::Version::Random));
    }
}
