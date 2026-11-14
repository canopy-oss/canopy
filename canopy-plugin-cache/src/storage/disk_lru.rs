use std::path::PathBuf;

use crate::{
    PluginIdentity,
    storage::{PluginCacheStorageError, PluginStorage, WriteTransaction},
};

use async_trait::async_trait;
use canopy_plugin_registry::PluginFilePath;
use tempfile::{TempDir, tempdir};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncWriteExt},
};
use tracing::warn;

impl From<std::io::Error> for PluginCacheStorageError {
    fn from(value: std::io::Error) -> Self {
        Self::EngineError(value.into())
    }
}

/// This implements a disk backed plugin store but it currently does not have any sort of eviction
/// policy in the event that you have space bounds. TODO: In the future this should let the user
/// configure a target disk space usage that if exceeded we delete plugins to make room.
pub struct DiskBackedPluginStorage {
    root_dir: PathBuf,
}

impl DiskBackedPluginStorage {
    pub fn new(root_dir: PathBuf) -> Self {
        DiskBackedPluginStorage { root_dir }
    }

    pub fn data_dir(&self) -> PathBuf {
        self.root_dir.join("data")
    }

    pub fn plugin_dir(&self, plugin: &PluginIdentity) -> PathBuf {
        self.data_dir()
            .join(plugin.name.to_string())
            .join(plugin.version.to_string())
    }

    pub fn trash_plugin_dir(&self, plugin: &PluginIdentity) -> PathBuf {
        self.trash_dir()
            .join(plugin.name.to_string())
            .join(plugin.version.to_string())
    }

    pub fn file_path(&self, plugin: &PluginIdentity, path: &PluginFilePath) -> PathBuf {
        self.plugin_dir(plugin).join(path)
    }

    pub fn trash_dir(&self) -> PathBuf {
        self.root_dir.join("trash")
    }

    pub async fn empty_trash(&self) -> Result<(), PluginCacheStorageError> {
        let mut deleted_plugins = tokio::fs::read_dir(self.trash_dir()).await?;

        while let Some(entry) = deleted_plugins.next_entry().await? {
            if !entry.file_type().await?.is_dir() {
                warn!(?entry, "found unexpected item in trash");

                continue;
            }

            let _ = tokio::fs::remove_dir_all(entry.path())
                .await
                .inspect_err(|e| warn!(?e, "failed to delete plugin in trash"));
        }

        Ok(())
    }
}

#[async_trait]
impl PluginStorage for DiskBackedPluginStorage {
    type Writer = TempFileTransactionWriter;

    async fn start_write(
        &self,
        plugin: &PluginIdentity,
    ) -> Result<Self::Writer, PluginCacheStorageError> {
        let temp_dir = tempdir()?;

        Ok(TempFileTransactionWriter {
            temp_dir,
            destination: self.plugin_dir(plugin),
        })
    }

    /// Returns true only for a fully committed plugin.
    async fn has(&self, plugin: &PluginIdentity) -> Result<bool, PluginCacheStorageError> {
        tokio::fs::try_exists(self.plugin_dir(plugin))
            .await
            .map_err(Into::into)
    }

    async fn open(
        &self,
        plugin: &PluginIdentity,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginCacheStorageError> {
        let file = File::open(self.file_path(plugin, path)).await.ok();

        Ok(file.map(|file| Box::new(file) as Box<dyn AsyncRead + Send + Unpin>))
    }

    async fn delete(&self, plugin: &PluginIdentity) -> Result<(), PluginCacheStorageError> {
        tokio::fs::rename(self.plugin_dir(plugin), self.trash_plugin_dir(plugin)).await?;

        // TODO: This should go into a background operation
        self.empty_trash().await
    }
}

pub struct TempFileTransactionWriter {
    temp_dir: TempDir,
    destination: PathBuf,
}

#[async_trait]
impl WriteTransaction for TempFileTransactionWriter {
    async fn write<R: tokio::io::AsyncRead + Send + Unpin>(
        &self,
        mut data: R,
        path: &PluginFilePath,
    ) -> Result<(), PluginCacheStorageError> {
        let write_path = self.temp_dir.path().join(path);

        // Ensure all required directories exist before moving
        if let Some(parent) = write_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut file = File::create(write_path).await?;

        tokio::io::copy(&mut data, &mut file).await?;

        file.flush().await?;

        Ok(())
    }

    async fn abort(self) {
        // Don't do anything because the temp file will be deleted when the writer drops
    }

    async fn commit(self) -> Result<(), PluginCacheStorageError> {
        // Ensure all required directories exist before moving
        if let Some(parent) = self.destination.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        tokio::fs::rename(self.temp_dir, self.destination)
            .await
            .map_err(Into::into)
    }
}
