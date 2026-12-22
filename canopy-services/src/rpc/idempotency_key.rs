use std::{fmt, str::FromStr};

use aws_lc_rs::digest::{Context, SHA256};
use canopy_server_repositories::idempotency::{
    IdempotencyKey as RepositoryIdempotencyKey, InvalidIdempotencyKey,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const HASH_SALT: &[u8] = b"canopy:idempotency-key:v1";

/// Validated RPC idempotency key for service-layer execution and deterministic derivation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IdempotencyKey(RepositoryIdempotencyKey);

impl IdempotencyKey {
    /// Generates a new random UUIDv4 [`IdempotencyKey`].
    pub fn generate() -> Self {
        Self(RepositoryIdempotencyKey::generate())
    }

    /// Derives a deterministic UUID [`IdempotencyKey`] by SHA-256 hashing `namespace` and `value`.
    pub fn from_string(namespace: &str, value: impl AsRef<[u8]>) -> Self {
        let mut context = Context::new(&SHA256);

        context.update(HASH_SALT);
        context.update(b"\0");
        context.update(namespace.as_bytes());
        context.update(b"\0");
        context.update(value.as_ref());

        let digest = context.finish();
        let bytes: [u8; 16] = digest.as_ref()[..16]
            .try_into()
            .expect("SHA-256 digest has at least 16 bytes");

        let inner = RepositoryIdempotencyKey::try_from(Uuid::from_bytes(bytes).to_string())
            .expect("UUID string satisfies IdempotencyKey");

        Self(inner)
    }

    /// Returns the raw key string slice.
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

impl From<RepositoryIdempotencyKey> for IdempotencyKey {
    fn from(value: RepositoryIdempotencyKey) -> Self {
        Self(value)
    }
}

impl From<IdempotencyKey> for RepositoryIdempotencyKey {
    fn from(value: IdempotencyKey) -> Self {
        value.0
    }
}

impl TryFrom<String> for IdempotencyKey {
    type Error = InvalidIdempotencyKey;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        RepositoryIdempotencyKey::try_from(value).map(Self)
    }
}

impl TryFrom<&str> for IdempotencyKey {
    type Error = InvalidIdempotencyKey;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        RepositoryIdempotencyKey::try_from(value).map(Self)
    }
}

impl FromStr for IdempotencyKey {
    type Err = InvalidIdempotencyKey;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_from(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_uuid_v4_and_derives_domain_separated_uuids() {
        let generated = IdempotencyKey::generate();
        let parsed = Uuid::parse_str(generated.as_str()).unwrap();

        assert_eq!(parsed.get_version(), Some(uuid::Version::Random));

        let a = IdempotencyKey::from_string("webhook", "msg_123");
        let b = IdempotencyKey::from_string("webhook", "msg_123");
        let c = IdempotencyKey::from_string("canopy", "msg_123");

        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(Uuid::parse_str(a.as_str()).is_ok());

        let repo_key: RepositoryIdempotencyKey = a.clone().into();

        assert_eq!(IdempotencyKey::from(repo_key), a);
    }
}
