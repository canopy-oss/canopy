use async_trait::async_trait;
use canopy_protocol::{PluginDigest, PluginFilePath};
use tokio::io::AsyncRead;

pub mod disk_lru;

pub use disk_lru::{DEFAULT_MAX_CACHE_BYTES, DiskBackedPluginStorage};

#[derive(Debug, thiserror::Error)]
pub enum PluginCacheStorageError {
    #[error("plugin cache storage engine error: {0}")]
    EngineError(#[source] anyhow::Error),
    #[error("write conflict, delete before retrying")]
    WriteConflict,
}

/// Stages uncompressed plugin files until commit. Implementations clean up uncommitted state on drop.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait WriteTransaction: Send + Sync {
    #[cfg_attr(any(test, feature = "mock"), mockall::concretize)]
    async fn write<R: tokio::io::AsyncRead + Send + Unpin>(
        &self,
        data: R,
        path: &PluginFilePath,
    ) -> Result<(), PluginCacheStorageError>;

    async fn abort(self);

    async fn commit(self) -> Result<(), PluginCacheStorageError>;
}

/// Local storage port for unpacked plugin bundle directories indexed by digest.
#[cfg_attr(
    any(test, feature = "mock"),
    mockall::automock(type Writer = MockWriteTransaction;)
)]
#[async_trait]
pub trait PluginCacheStorage: Send + Sync {
    type Writer: WriteTransaction;

    async fn start_write(
        &self,
        digest: &PluginDigest,
    ) -> Result<Self::Writer, PluginCacheStorageError>;

    /// Returns true only for a fully committed plugin directory.
    async fn has(&self, digest: &PluginDigest) -> Result<bool, PluginCacheStorageError>;

    async fn open(
        &self,
        digest: &PluginDigest,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginCacheStorageError>;

    async fn delete(&self, digest: &PluginDigest) -> Result<(), PluginCacheStorageError>;
}
