use std::{fmt, str::FromStr};

use canopy_api_client::types as api_types;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Validated `Idempotency-Key` header value backed by the OpenAPI schema.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IdempotencyKey(api_types::IdempotencyKey);

impl IdempotencyKey {
    /// Generates a new random UUIDv4 [`IdempotencyKey`].
    pub fn generate() -> Self {
        let key = api_types::IdempotencyKey::try_from(Uuid::new_v4().to_string())
            .expect("UUIDv4 string satisfies IdempotencyKey schema");

        Self(key)
    }

    /// Returns the raw header value slice.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl AsRef<str> for IdempotencyKey {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<api_types::IdempotencyKey> for IdempotencyKey {
    fn from(value: api_types::IdempotencyKey) -> Self {
        Self(value)
    }
}

impl From<IdempotencyKey> for api_types::IdempotencyKey {
    fn from(value: IdempotencyKey) -> Self {
        value.0
    }
}

impl TryFrom<String> for IdempotencyKey {
    type Error = canopy_api_client::types::error::ConversionError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        api_types::IdempotencyKey::try_from(value).map(Self)
    }
}

impl TryFrom<&str> for IdempotencyKey {
    type Error = canopy_api_client::types::error::ConversionError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        api_types::IdempotencyKey::try_from(value).map(Self)
    }
}

impl FromStr for IdempotencyKey {
    type Err = canopy_api_client::types::error::ConversionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_from(s)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn generates_uuid_v4_idempotency_key_and_validates_inputs() {
        let generated = IdempotencyKey::generate();
        let parsed = Uuid::parse_str(generated.as_str()).unwrap();

        assert_eq!(parsed.get_version(), Some(uuid::Version::Random));
        assert!(IdempotencyKey::try_from("custom-key_123").is_ok());
        assert!(IdempotencyKey::try_from("").is_err());
        assert!(IdempotencyKey::try_from("has space").is_err());
    }
}
