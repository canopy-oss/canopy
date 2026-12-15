use std::path::{Path, PathBuf};

use async_trait::async_trait;
use canopy_plugin_registry::{InvalidFilePath, PluginData, PluginFilePath, PluginIdentity};
use serde::{Deserialize, Serialize};

pub mod fs;
pub mod normalized_path;

pub use fs::FsPluginPackageStore;
pub use normalized_path::{NormalizedPath, NormalizedPathError};

/// Serialized plugin identity stored in `plugin.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildManifest {
    #[serde(flatten)]
    pub identity: PluginIdentity,
}

impl BuildManifest {
    pub fn new(identity: PluginIdentity) -> Self {
        Self { identity }
    }

    pub fn base_path(&self) -> String {
        format!(
            "/plugins/{}/{}/files",
            self.identity.name, self.identity.version
        )
    }
}

impl From<PluginIdentity> for BuildManifest {
    fn from(identity: PluginIdentity) -> Self {
        Self::new(identity)
    }
}

/// Errors returned by [`PluginPackageStore`] storage operations.
#[derive(Debug, thiserror::Error)]
pub enum PluginPackageError {
    #[error("output directory already exists: {}", .0.display())]
    OutputAlreadyExists(PathBuf),
    #[error("build output path is outside Cargo target directory")]
    BuildOutputOutsideTarget,
    #[error("build output path is not a regular directory: {}", .0.display())]
    InvalidBuildOutputPath(PathBuf),
    #[error("plugin files cannot be symlinks")]
    SymlinkNotAllowed,
    #[error("plugin may only contain regular files")]
    NonRegularFile,
    #[error(transparent)]
    InvalidFilePath(#[from] InvalidFilePath),
    #[error("invalid plugin manifest: {0}")]
    InvalidManifest(#[source] anyhow::Error),
    #[error("plugin package storage error: {0}")]
    Storage(#[source] anyhow::Error),
}

/// Filesystem storage operations for staged and built plugin directories.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PluginPackageStore: Send + Sync {
    fn current_dir(&self) -> Result<PathBuf, PluginPackageError>;

    fn path_exists(&self, path: &Path) -> bool;

    fn is_file(&self, path: &Path) -> bool;

    fn clean_public(&self, target: &Path, public: &Path) -> Result<(), PluginPackageError>;

    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, PluginPackageError>;

    fn stage_output(
        &self,
        public: &Path,
        manifest: &BuildManifest,
        output: &Path,
    ) -> Result<(), PluginPackageError>;

    async fn read_manifest(&self, directory: &Path) -> Result<BuildManifest, PluginPackageError>;

    fn list_files(
        &self,
        directory: &Path,
    ) -> Result<Vec<(PluginFilePath, PathBuf)>, PluginPackageError>;

    fn open_plugin_data(&self, files: Vec<(PluginFilePath, PathBuf)>) -> PluginData;
}
