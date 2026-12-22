use zeroize::{Zeroize, ZeroizeOnDrop};

mod generator;

pub use generator::TokenGenerator;

/// High-entropy plaintext token whose backing memory is zeroized on drop.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SecretToken(String);

impl SecretToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for SecretToken {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<String> for SecretToken {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretToken([redacted])")
    }
}

/// Non-secret display prefix and digest stored for a generated token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicToken {
    pub prefix: String,
    pub hash: Vec<u8>,
}

/// Generates paired secret and public token representations and hashes raw tokens for lookup.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait TokenFactory: Send + Sync {
    fn generate(&self, prefix: &str) -> (SecretToken, PublicToken);

    fn matches(&self, prefix: &str, raw: &str) -> bool;

    fn hash(&self, raw: &str) -> Vec<u8>;
}
