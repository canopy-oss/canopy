use crate::PluginIdentity;
use async_trait::async_trait;
use tokio::io::AsyncRead;

pub use canopy_plugin_registry::PluginFilePath;

pub mod disk_lru;

#[derive(Debug, thiserror::Error)]
pub enum PluginCacheStorageError {
    #[error("plugin cache storage engine error: {0}")]
    EngineError(anyhow::Error),
    #[error("write conflict, delete before retrying")]
    WriteConflict,
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
/// Stages files until commit. Implementations must clean up uncommitted state on
/// drop (including cancellation) and on a failed commit.
pub trait WriteTransaction: Send + Sync {
    #[cfg_attr(feature = "mock", mockall::concretize)]
    async fn write<R: tokio::io::AsyncRead + Send + Unpin>(
        &self,
        data: R,
        path: &PluginFilePath,
    ) -> Result<(), PluginCacheStorageError>;

    async fn abort(self);

    async fn commit(self) -> Result<(), PluginCacheStorageError>;
}

#[cfg_attr(
    feature = "mock",
    mockall::automock(type Reader = std::io::Cursor<Vec<u8>>; type Writer = MockWriteTransaction;)
)]
#[async_trait]
pub trait PluginStorage: Send + Sync {
    type Reader: AsyncRead;
    type Writer: WriteTransaction;

    async fn start_write(
        &self,
        plugin: &PluginIdentity,
    ) -> Result<Self::Writer, PluginCacheStorageError>;

    /// Returns true only for a fully committed plugin.
    async fn has(&self, plugin: &PluginIdentity) -> Result<bool, PluginCacheStorageError>;

    async fn open(
        &self,
        plugin: &PluginIdentity,
        path: &PluginFilePath,
    ) -> Result<Option<Self::Reader>, PluginCacheStorageError>;

    async fn delete(&self, plugin: &PluginIdentity) -> Result<(), PluginCacheStorageError>;
}
