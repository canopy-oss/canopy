use std::{fmt, str::FromStr};

use aws_lc_rs::{
    constant_time::verify_slices_are_equal,
    digest::{SHA256, digest},
    rand::fill,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use zeroize::Zeroizing;

/// High-entropy URL-safe base64 secret with redacted debug output and zeroization on drop.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Generates a random secret with `num_bytes` of OS-backed entropy.
    pub fn generate(num_bytes: usize) -> Self {
        let mut bytes = Zeroizing::new(vec![0u8; num_bytes]);
        fill(&mut bytes).expect("system CSPRNG failure");

        Self(Zeroizing::new(URL_SAFE_NO_PAD.encode(&*bytes)))
    }

    pub fn from_raw(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn into_string(self) -> String {
        (*self.0).clone()
    }

    /// Returns the lowercase hexadecimal SHA-256 digest of this secret.
    pub fn sha256_hex(&self) -> String {
        hex::encode(digest(&SHA256, self.0.as_bytes()))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid PKCE S256 code challenge: expected 43 base64url characters without padding")]
pub struct InvalidPkceChallenge;

/// Validated RFC 7636 PKCE `S256` code challenge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkceChallenge(String);

impl PkceChallenge {
    /// Parses a validated 43-character base64url `S256` code challenge.
    pub fn parse(value: impl Into<String>) -> Result<Self, InvalidPkceChallenge> {
        let value = value.into();

        if value.len() == 43
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            Ok(Self(value))
        } else {
            Err(InvalidPkceChallenge)
        }
    }

    /// Computes the `S256` code challenge for `verifier`.
    pub fn from_verifier(verifier: &str) -> Self {
        let hash = digest(&SHA256, verifier.as_bytes());

        Self(URL_SAFE_NO_PAD.encode(hash.as_ref()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }

    /// Validates an RFC 7636 PKCE `S256` verifier against this challenge in constant time.
    pub fn verify(&self, verifier: &str) -> bool {
        if !(43..=128).contains(&verifier.len())
            || !verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
        {
            return false;
        }

        let computed = Self::from_verifier(verifier);

        verify_slices_are_equal(computed.0.as_bytes(), self.0.as_bytes()).is_ok()
    }
}

impl TryFrom<String> for PkceChallenge {
    type Error = InvalidPkceChallenge;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl FromStr for PkceChallenge {
    type Err = InvalidPkceChallenge;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_rfc_7636_appendix_b_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

        let challenge = PkceChallenge::from_verifier(verifier);

        assert_eq!(challenge.as_str(), expected);
        assert!(challenge.verify(verifier));
        assert!(!challenge.verify("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXl"));
    }

    #[test]
    fn parse_accepts_valid_challenges_and_rejects_malformed_inputs() {
        let valid = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

        assert_eq!(PkceChallenge::parse(valid).unwrap().as_str(), valid);
        assert_eq!(valid.parse::<PkceChallenge>().unwrap().as_str(), valid);

        assert_eq!(
            PkceChallenge::try_from(valid.to_owned()).unwrap().as_str(),
            valid
        );

        let too_short = "a".repeat(42);
        let too_long = "a".repeat(44);
        let with_padding = format!("{}=", "a".repeat(42));
        let with_plus = format!("{}+", "a".repeat(42));
        let with_slash = format!("{}/", "a".repeat(42));
        let with_space = format!("{} ", "a".repeat(42));

        for invalid in [
            "",
            too_short.as_str(),
            too_long.as_str(),
            with_padding.as_str(),
            with_plus.as_str(),
            with_slash.as_str(),
            with_space.as_str(),
        ] {
            assert_eq!(
                PkceChallenge::parse(invalid),
                Err(InvalidPkceChallenge),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn verify_enforces_rfc_7636_verifier_length_and_charset() {
        let min_verifier = "a".repeat(43);
        let max_verifier = "a".repeat(128);
        let unreserved_verifier = format!("{}-._~", "A".repeat(39));

        for verifier in [&min_verifier, &max_verifier, &unreserved_verifier] {
            let challenge = PkceChallenge::from_verifier(verifier);

            assert!(challenge.verify(verifier));
        }

        let too_short = "a".repeat(42);
        let too_long = "a".repeat(129);
        let bad_char = format!("{}!", "a".repeat(42));

        for invalid in [&too_short, &too_long, &bad_char] {
            let challenge = PkceChallenge::from_verifier(invalid);

            assert!(!challenge.verify(invalid));
        }
    }

    #[test]
    fn secret_redacts_debug_output_and_hashes_deterministically() {
        let secret = Secret::from_raw("super-secret-value");

        assert_eq!(format!("{secret:?}"), "Secret([redacted])");
        assert_eq!(
            secret.sha256_hex(),
            Secret::from_raw("super-secret-value").sha256_hex()
        );
        assert_ne!(secret.sha256_hex(), Secret::from_raw("other").sha256_hex());
    }
}
