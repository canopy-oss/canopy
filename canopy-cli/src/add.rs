//! Packing local directories or npm package specs into `.tgz` archives via `npm pack`.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;

use crate::build::{BuildRequest, PluginBuildError, PluginBuildService};

mod cli;

pub use cli::CliNpmPacker;

/// Errors returned by [`NpmPacker`].
#[derive(Debug, thiserror::Error)]
pub enum NpmPackError {
    #[error("npm pack failed: {0}")]
    Command(#[source] anyhow::Error),
}

/// Outbound port that packs an npm package spec or local directory into a `.tgz` file.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait NpmPacker: Send + Sync {
    async fn pack(&self, target: &str, dest_dir: &Path) -> Result<PathBuf, NpmPackError>;
}

/// Errors returned by [`PluginAddService`].
#[derive(Debug, thiserror::Error)]
pub enum PluginAddError {
    #[error("plugin target must not be empty")]
    EmptyTarget,
    #[error("plugin target must not begin with '-'")]
    InvalidTarget,
    #[error(transparent)]
    Build(#[from] PluginBuildError),
    #[error(transparent)]
    Pack(#[from] NpmPackError),
    #[error("failed to read packed plugin archive: {0}")]
    Io(#[source] anyhow::Error),
}

/// Builds local plugin directories when needed and packs npm targets into `.tgz` bytes.
pub struct PluginAddService {
    builder: Arc<PluginBuildService>,
    packer: Arc<dyn NpmPacker>,
}

impl PluginAddService {
    pub fn new(builder: Arc<PluginBuildService>, packer: Arc<dyn NpmPacker>) -> Self {
        Self { builder, packer }
    }

    /// Produces an `npm pack` `.tgz` byte buffer for either a local directory or an npm package spec.
    pub async fn pack_target(&self, target: &str) -> Result<Vec<u8>, PluginAddError> {
        let trimmed = target.trim();

        if trimmed.is_empty() {
            return Err(PluginAddError::EmptyTarget);
        }

        if trimmed.starts_with('-') {
            return Err(PluginAddError::InvalidTarget);
        }

        let path = Path::new(trimmed);

        let pack_spec = if path.is_dir() {
            self.builder
                .build(&BuildRequest {
                    manifest_path: Some(path.to_path_buf()),
                    output: None,
                })
                .await?;

            let canonical =
                std::fs::canonicalize(path).map_err(|error| PluginAddError::Io(error.into()))?;

            canonical.to_string_lossy().into_owned()
        } else {
            trimmed.to_owned()
        };

        let temp_dir = tempfile::tempdir().map_err(|error| PluginAddError::Io(error.into()))?;
        let archive_path = self.packer.pack(&pack_spec, temp_dir.path()).await?;

        let bytes = tokio::fs::read(&archive_path)
            .await
            .map_err(|error| PluginAddError::Io(error.into()))?;

        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[tokio::test]
    async fn packs_remote_npm_spec_without_local_build_and_reads_archive_bytes() {
        let mut packer = MockNpmPacker::new();

        packer
            .expect_pack()
            .once()
            .withf(|target, _| target == "@canopy/plugin-chat@1.0.0")
            .returning(|_, dest_dir| {
                let path = dest_dir.join("canopy-plugin-chat-1.0.0.tgz");
                fs::write(&path, b"fake-tgz").unwrap();

                Ok(path)
            });

        let service = PluginAddService::new(Arc::new(PluginBuildService::new()), Arc::new(packer));

        let bytes = service
            .pack_target("@canopy/plugin-chat@1.0.0")
            .await
            .unwrap();

        assert_eq!(bytes, b"fake-tgz");
    }

    #[tokio::test]
    async fn rejects_empty_and_flag_like_targets() {
        let service = PluginAddService::new(
            Arc::new(PluginBuildService::new()),
            Arc::new(MockNpmPacker::new()),
        );

        let empty = service.pack_target("   ").await.unwrap_err();
        let flag = service
            .pack_target("--registry=https://evil.test")
            .await
            .unwrap_err();

        assert!(matches!(empty, PluginAddError::EmptyTarget));
        assert!(matches!(flag, PluginAddError::InvalidTarget));
    }

    #[tokio::test]
    async fn builds_local_plugin_directory_before_calling_npm_pack() {
        let temp = tempfile::tempdir().unwrap();
        let project_dir = temp.path().join("demo");
        let src_dir = project_dir.join("src");

        fs::create_dir_all(&src_dir).unwrap();

        fs::write(
            project_dir.join("package.json"),
            r#"{"name":"@acme/demo","version":"1.0.0","files":["dist"]}"#,
        )
        .unwrap();

        fs::write(
            src_dir.join("frontend.tsx"),
            "import { mount, View } from \"nsh\";\nmount(() => <View />);\n",
        )
        .unwrap();

        let expected_target = fs::canonicalize(&project_dir)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let dist_frontend = project_dir.join("dist/files/frontend.js");
        let mut packer = MockNpmPacker::new();

        packer
            .expect_pack()
            .once()
            .withf(move |target, _| target == expected_target && dist_frontend.is_file())
            .returning(|_, dest_dir| {
                let path = dest_dir.join("acme-demo-1.0.0.tgz");
                fs::write(&path, b"built-tgz").unwrap();

                Ok(path)
            });

        let service = PluginAddService::new(Arc::new(PluginBuildService::new()), Arc::new(packer));

        let bytes = service
            .pack_target(&project_dir.display().to_string())
            .await
            .unwrap();

        assert_eq!(bytes, b"built-tgz");
    }
}
