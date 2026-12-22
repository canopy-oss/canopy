use std::time::SystemTime;

#[cfg(not(target_arch = "wasm32"))]
pub mod file;
#[cfg(feature = "keyring")]
pub mod keyring;

use crate::services::auth::{AccessToken, ProfileName, ServerOrigin};

/// Stored OAuth token set for a profile on a server origin.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Credentials {
    pub access_token: AccessToken,
    pub refresh_token: String,
    pub expires_at: SystemTime,
}

/// Errors returned by [`CredentialStore`] implementations.
#[derive(Debug, thiserror::Error)]
pub enum CredentialStoreError {
    #[error("credentials not found")]
    Missing,
    #[error("credential store failed: {0}")]
    Storage(#[from] anyhow::Error),
}

/// Outbound port for storing and retrieving OAuth [`Credentials`] keyed by `(ProfileName, ServerOrigin)`.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait CredentialStore: Send + Sync {
    fn load(
        &self,
        profile: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<Credentials, CredentialStoreError>;

    fn save(
        &self,
        profile: &ProfileName,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), CredentialStoreError>;

    fn clear(
        &self,
        profile: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<(), CredentialStoreError>;
}

/// Formats the canonical storage key for `(profile, origin)`.
#[cfg(any(not(target_arch = "wasm32"), feature = "keyring"))]
pub(crate) fn storage_key(profile: &ProfileName, origin: &ServerOrigin) -> String {
    format!("{profile}@{}", origin.as_str())
}
