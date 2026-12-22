#[cfg(target_arch = "wasm32")]
pub mod browser;
#[cfg(not(target_arch = "wasm32"))]
pub mod file;

use crate::services::auth::{ProfileName, ServerOrigin};

/// Non-secret metadata for a named Canopy server profile.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    pub name: ProfileName,
    pub server: ServerOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Errors returned by [`ProfileStore`] implementations.
#[derive(Debug, thiserror::Error)]
pub enum ProfileStoreError {
    #[error("profile store failed: {0}")]
    Storage(#[from] anyhow::Error),
}

/// Outbound port for persisting named [`Profile`] entries.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait ProfileStore: Send + Sync {
    fn list(&self) -> Result<Vec<Profile>, ProfileStoreError>;

    fn get(&self, name: &ProfileName) -> Result<Option<Profile>, ProfileStoreError>;

    fn upsert(&self, profile: &Profile) -> Result<(), ProfileStoreError>;

    fn remove(&self, name: &ProfileName) -> Result<(), ProfileStoreError>;
}
