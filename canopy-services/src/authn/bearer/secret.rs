use aws_lc_rs::{
    digest::{SHA256, digest},
    rand::fill,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

/// Recognizable prefix for Canopy API tokens.
pub const API_TOKEN_PREFIX: &str = "cnp_";

const SECRET_BYTES: usize = 32;
const DISPLAY_PREFIX_LEN: usize = 12;

/// Generated plaintext API token along with its non-secret display prefix and SHA-256 hash.
pub(crate) struct GeneratedApiTokenSecret {
    pub plaintext: String,
    pub prefix: String,
    pub hash: Vec<u8>,
}

/// Generates a high-entropy `cnp_`-prefixed API token.
pub(crate) fn generate() -> GeneratedApiTokenSecret {
    let mut bytes = [0u8; SECRET_BYTES];

    fill(&mut bytes).expect("system CSPRNG failure");

    let plaintext = format!("{API_TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
    let prefix = plaintext.chars().take(DISPLAY_PREFIX_LEN).collect();
    let hash = hash(&plaintext);

    GeneratedApiTokenSecret {
        plaintext,
        prefix,
        hash,
    }
}

/// Returns whether `raw` carries the Canopy API token prefix.
pub fn is_api_token(raw: &str) -> bool {
    raw.starts_with(API_TOKEN_PREFIX)
}

/// Computes the SHA-256 digest stored for an API token.
pub fn hash(raw: &str) -> Vec<u8> {
    digest(&SHA256, raw.as_bytes()).as_ref().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_unique_prefixed_tokens_with_matching_hashes() {
        let first = generate();
        let second = generate();

        assert!(is_api_token(&first.plaintext));
        assert!(is_api_token(&second.plaintext));
        assert_ne!(first.plaintext, second.plaintext);
        assert_eq!(first.prefix.len(), DISPLAY_PREFIX_LEN);
        assert!(first.plaintext.starts_with(&first.prefix));
        assert_eq!(first.hash, hash(&first.plaintext));
        assert!(!is_api_token("oauth-opaque-token"));
    }
}
