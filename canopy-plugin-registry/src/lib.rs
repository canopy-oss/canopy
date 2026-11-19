use std::marker::Unpin;

use async_trait::async_trait;
use futures::stream::BoxStream;
use tokio::io::AsyncRead;

mod plugin_file_path;
mod plugin_name;
mod plugin_version;

pub use plugin_file_path::{InvalidFilePath, PluginFilePath};
pub use plugin_name::{InvalidName, PluginName};
pub use plugin_version::{InvalidVersion, PluginVersion};

#[cfg(feature = "oci")]
pub mod oci;

#[derive(Debug, Clone, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PluginIdentity {
    pub name: PluginName,
    pub version: PluginVersion,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginSourceError {
    #[error("plugin source engine error: {0}")]
    EngineError(anyhow::Error),
    #[error("failed to load, plugin unavailable")]
    PluginUnavailable,
    #[error("invalid plugin identity for engine")]
    InvalidPluginIdentity,
    #[error("invalid plugin data, invalid manifest")]
    InvalidPluginManifest,
    #[error("invalid plugin data, invalid package contents")]
    InvalidPluginPackageContents,
}

impl From<tokio::io::Error> for PluginSourceError {
    fn from(value: tokio::io::Error) -> Self {
        Self::EngineError(value.into())
    }
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginSource: Send + Sync {
    async fn fetch(&self, identity: &PluginIdentity) -> Result<PluginData, PluginSourceError>;
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginPublisher: Send + Sync {
    async fn write(
        &self,
        identity: &PluginIdentity,
        data: PluginData,
    ) -> Result<(), PluginSourceError>;
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PluginConfig {
    // TODO: I'm sure something will need to go here eventually.
}

pub struct FileStream {
    pub path: PluginFilePath,
    /// The exact number of uncompressed bytes supplied by the reader.
    pub size: u64,
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid plugin file: {0}")]
pub struct InvalidPluginFile(#[source] anyhow::Error);

impl From<tokio::io::Error> for InvalidPluginFile {
    fn from(value: tokio::io::Error) -> Self {
        Self(value.into())
    }
}

impl From<InvalidFilePath> for InvalidPluginFile {
    fn from(value: InvalidFilePath) -> Self {
        Self(value.into())
    }
}

impl From<InvalidPluginFile> for PluginSourceError {
    fn from(value: InvalidPluginFile) -> Self {
        Self::EngineError(value.into())
    }
}

pub struct PluginData {
    pub config: PluginConfig,
    /// Read each file completely before advancing to the next entry.
    pub files: BoxStream<'static, Result<FileStream, PluginSourceError>>,
}
