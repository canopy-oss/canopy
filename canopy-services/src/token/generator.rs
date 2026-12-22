use aws_lc_rs::{
    digest::{SHA256, digest},
    rand::fill,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use zeroize::Zeroize;

use super::{PublicToken, SecretToken, TokenFactory};

const SECRET_BYTES: usize = 32;
const DISPLAY_PREFIX_LEN: usize = 12;

/// Cryptographic generator for prefixed URL-safe tokens with SHA-256 digests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TokenGenerator;

impl TokenGenerator {
    pub const fn new() -> Self {
        Self
    }
}

impl TokenFactory for TokenGenerator {
    fn generate(&self, prefix: &str) -> (SecretToken, PublicToken) {
        let mut bytes = [0u8; SECRET_BYTES];

        fill(&mut bytes).expect("system CSPRNG failure");

        let encoded = URL_SAFE_NO_PAD.encode(bytes);

        bytes.zeroize();

        let plaintext = format!("{prefix}{encoded}");
        let display_prefix = plaintext.chars().take(DISPLAY_PREFIX_LEN).collect();
        let hash = self.hash(&plaintext);

        (
            SecretToken::new(plaintext),
            PublicToken {
                prefix: display_prefix,
                hash,
            },
        )
    }

    fn matches(&self, prefix: &str, raw: &str) -> bool {
        raw.starts_with(prefix)
    }

    fn hash(&self, raw: &str) -> Vec<u8> {
        digest(&SHA256, raw.as_bytes()).as_ref().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use zeroize::Zeroize;

    use super::*;

    #[test]
    fn generates_unique_prefixed_tokens_with_matching_public_representations() {
        let generator = TokenGenerator::new();

        let (first_secret, first_public) = generator.generate("cwh_");
        let (second_secret, second_public) = generator.generate("cwh_");

        assert!(generator.matches("cwh_", first_secret.as_str()));
        assert!(generator.matches("cwh_", second_secret.as_str()));
        assert_ne!(first_secret, second_secret);
        assert_ne!(first_public.hash, second_public.hash);

        assert_eq!(first_public.prefix.len(), DISPLAY_PREFIX_LEN);
        assert!(first_secret.as_str().starts_with(&first_public.prefix));
        assert_eq!(first_public.hash, generator.hash(first_secret.as_str()));

        assert!(!generator.matches("cwh_", "cnp_other_prefix"));
        assert!(!generator.matches("cwh_", ""));
    }

    #[test]
    fn secret_token_redacts_debug_and_zeroizes() {
        let generator = TokenGenerator::default();
        let (mut secret, _) = generator.generate("cnp_");

        assert_eq!(format!("{secret:?}"), "SecretToken([redacted])");

        secret.zeroize();

        assert!(secret.as_str().is_empty());
    }
}
