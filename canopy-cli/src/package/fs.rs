use std::{
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use async_trait::async_trait;
use canopy_plugin_registry::{FileStream, PluginConfig, PluginData, PluginFilePath};
use futures::{StreamExt, stream};

use crate::package::{BuildManifest, PluginPackageError, PluginPackageStore};

/// Local filesystem implementation of [`PluginPackageStore`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FsPluginPackageStore;

impl FsPluginPackageStore {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl PluginPackageStore for FsPluginPackageStore {
    fn current_dir(&self) -> Result<PathBuf, PluginPackageError> {
        std::env::current_dir().map_err(|error| PluginPackageError::Storage(error.into()))
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists() || path.is_symlink()
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn clean_public(&self, target: &Path, public: &Path) -> Result<(), PluginPackageError> {
        let relative = public
            .strip_prefix(target)
            .map_err(|_| PluginPackageError::BuildOutputOutsideTarget)?;

        let mut current = target.to_path_buf();

        for part in relative.components() {
            if !matches!(part, Component::Normal(_)) {
                return Err(PluginPackageError::InvalidBuildOutputPath(
                    public.to_path_buf(),
                ));
            }

            current.push(part);

            match std::fs::symlink_metadata(&current) {
                Ok(metadata) => {
                    if !metadata.is_dir() || metadata.file_type().is_symlink() {
                        return Err(PluginPackageError::InvalidBuildOutputPath(current));
                    }
                }
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(PluginPackageError::Storage(error.into())),
            }
        }

        if public.exists() {
            std::fs::remove_dir_all(public)
                .map_err(|error| PluginPackageError::Storage(error.into()))?;
        }

        Ok(())
    }

    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, PluginPackageError> {
        std::fs::read(path).map_err(|error| {
            PluginPackageError::Storage(anyhow::anyhow!("read {}: {error}", path.display()))
        })
    }

    fn stage_output(
        &self,
        public: &Path,
        manifest: &BuildManifest,
        output: &Path,
    ) -> Result<(), PluginPackageError> {
        if self.path_exists(output) {
            return Err(PluginPackageError::OutputAlreadyExists(
                output.to_path_buf(),
            ));
        }

        let parent = output.parent().ok_or_else(|| {
            PluginPackageError::Storage(anyhow::anyhow!("output directory has no parent"))
        })?;

        std::fs::create_dir_all(parent)
            .map_err(|error| PluginPackageError::Storage(error.into()))?;

        let staging = tempfile::tempdir_in(parent)
            .map_err(|error| PluginPackageError::Storage(error.into()))?;

        let destination = staging.path().join("files");

        std::fs::create_dir_all(&destination)
            .map_err(|error| PluginPackageError::Storage(error.into()))?;

        for (path, source) in self.list_files(public)? {
            let target = destination.join(path.as_path());

            let target_parent = target.parent().ok_or_else(|| {
                PluginPackageError::Storage(anyhow::anyhow!("plugin file has no parent"))
            })?;

            std::fs::create_dir_all(target_parent)
                .map_err(|error| PluginPackageError::Storage(error.into()))?;

            std::fs::copy(source, target)
                .map_err(|error| PluginPackageError::Storage(error.into()))?;
        }

        let manifest_bytes = serde_json::to_vec_pretty(manifest)
            .map_err(|error| PluginPackageError::Storage(error.into()))?;

        std::fs::write(staging.path().join("plugin.json"), manifest_bytes)
            .map_err(|error| PluginPackageError::Storage(error.into()))?;

        std::fs::rename(staging.path(), output).map_err(|error| {
            PluginPackageError::Storage(anyhow::anyhow!(
                "publish completed plugin directory: {error}"
            ))
        })?;

        Ok(())
    }

    async fn read_manifest(&self, directory: &Path) -> Result<BuildManifest, PluginPackageError> {
        let manifest_path = directory.join("plugin.json");

        let bytes = tokio::fs::read(&manifest_path)
            .await
            .map_err(|error| PluginPackageError::Storage(error.into()))?;

        serde_json::from_slice(&bytes)
            .map_err(|error| PluginPackageError::InvalidManifest(error.into()))
    }

    fn list_files(
        &self,
        directory: &Path,
    ) -> Result<Vec<(PluginFilePath, PathBuf)>, PluginPackageError> {
        let mut files = Vec::new();

        for entry in walkdir::WalkDir::new(directory).follow_links(false) {
            let entry = entry.map_err(|error| PluginPackageError::Storage(error.into()))?;

            if entry.file_type().is_symlink() {
                return Err(PluginPackageError::SymlinkNotAllowed);
            }

            if entry.file_type().is_dir() {
                continue;
            }

            if !entry.file_type().is_file() {
                return Err(PluginPackageError::NonRegularFile);
            }

            let relative = entry
                .path()
                .strip_prefix(directory)
                .map_err(|error| PluginPackageError::Storage(error.into()))?;

            let path = PluginFilePath::new(relative)?;
            files.push((path, entry.path().to_owned()));
        }

        files.sort_by(|left, right| left.0.as_path().cmp(right.0.as_path()));

        Ok(files)
    }

    fn open_plugin_data(&self, files: Vec<(PluginFilePath, PathBuf)>) -> PluginData {
        PluginData {
            config: PluginConfig {},
            files: stream::iter(files)
                .then(|(path, source)| async move {
                    let reader = tokio::fs::File::open(source).await?;
                    let size = reader.metadata().await?.len();

                    Ok(FileStream {
                        path,
                        size,
                        reader: Box::new(reader),
                    })
                })
                .boxed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    use super::*;

    fn fixture() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        let files = directory.path().join("files");

        std::fs::create_dir_all(files.join("assets")).unwrap();

        std::fs::write(
            directory.path().join("plugin.json"),
            br#"{"name":"test/plugin","version":"1.0.0"}"#,
        )
        .unwrap();

        std::fs::write(files.join("index.html"), "<html>plugin</html>").unwrap();
        std::fs::write(files.join("server.wasm"), "component").unwrap();
        std::fs::write(files.join("assets/app.js"), "javascript").unwrap();

        directory
    }

    #[tokio::test]
    async fn streams_directory_files_in_sorted_order() {
        let store = FsPluginPackageStore::new();
        let directory = fixture();

        let files = store.list_files(&directory.path().join("files")).unwrap();
        let mut data = store.open_plugin_data(files);
        let mut paths = Vec::new();

        while let Some(file) = data.files.next().await {
            let mut file = file.unwrap();
            let mut content = Vec::new();

            file.reader.read_to_end(&mut content).await.unwrap();

            assert_eq!(file.size, content.len() as u64);
            paths.push(file.path.to_string());
        }

        assert_eq!(paths, ["assets/app.js", "index.html", "server.wasm"]);
    }

    #[cfg(unix)]
    #[test]
    fn list_files_rejects_symlinks() {
        let store = FsPluginPackageStore::new();
        let directory = fixture();

        std::os::unix::fs::symlink(
            directory.path().join("plugin.json"),
            directory.path().join("files/link"),
        )
        .unwrap();

        let error = store
            .list_files(&directory.path().join("files"))
            .unwrap_err();

        assert!(matches!(error, PluginPackageError::SymlinkNotAllowed));
    }

    #[cfg(unix)]
    #[test]
    fn clean_public_refuses_symlinked_build_output() {
        let store = FsPluginPackageStore::new();
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        let outside = temp.path().join("source");

        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "source").unwrap();
        std::os::unix::fs::symlink(&outside, target.join("dx")).unwrap();

        let error = store
            .clean_public(&target, &target.join("dx/app/release/web/public"))
            .unwrap_err();

        assert!(matches!(
            error,
            PluginPackageError::InvalidBuildOutputPath(_)
        ));
        assert!(outside.join("keep").exists());
    }

    #[tokio::test]
    async fn read_manifest_validates_plugin_identity() {
        let store = FsPluginPackageStore::new();
        let directory = fixture();

        let manifest = store.read_manifest(directory.path()).await.unwrap();

        assert_eq!(manifest.identity.name.as_str(), "test/plugin");
        assert_eq!(manifest.identity.version.as_str(), "1.0.0");

        std::fs::write(
            directory.path().join("plugin.json"),
            br#"{"name":"INVALID","version":"1.0.0"}"#,
        )
        .unwrap();

        let error = store.read_manifest(directory.path()).await.unwrap_err();

        assert!(matches!(error, PluginPackageError::InvalidManifest(_)));
    }
}
