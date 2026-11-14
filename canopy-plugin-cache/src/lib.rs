use async_trait::async_trait;
use canopy_plugin_registry::PluginSourceError;
use tokio::io::AsyncRead;

pub use canopy_plugin_registry::{
    InvalidFilePath, InvalidName, InvalidPluginFile, InvalidVersion, PluginFilePath,
    PluginIdentity, PluginName, PluginVersion,
};

mod read_through;

pub mod storage;

pub use read_through::ReadThroughCache;

use crate::storage::PluginCacheStorageError;

#[derive(Debug, thiserror::Error)]
pub enum PluginCacheError {
    #[error("provider error: {0}")]
    ProviderError(anyhow::Error),
    #[error("failed to load, plugin unavailable")]
    PluginUnavailable,
}

impl From<PluginCacheStorageError> for PluginCacheError {
    fn from(value: PluginCacheStorageError) -> Self {
        Self::ProviderError(value.into())
    }
}

impl From<PluginSourceError> for PluginCacheError {
    fn from(value: PluginSourceError) -> Self {
        match value {
            PluginSourceError::PluginUnavailable => PluginCacheError::PluginUnavailable,
            _ => Self::ProviderError(value.into()),
        }
    }
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginCache: Send + Sync {
    async fn open(
        &self,
        plugin: &PluginIdentity,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginCacheError>;
}
