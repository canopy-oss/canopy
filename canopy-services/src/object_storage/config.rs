use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};

use object_store::{ObjectStore, prefix::PrefixStore};
use serde::{Deserialize, Serialize};
use url::Url;

use super::{
    BucketObjectStorage, BucketObjectStorageConfig, DiskObjectStorage, ObjectKey, ObjectStorage,
    ObjectStorageError, bucket::DEFAULT_MULTIPART_MAX_CONCURRENCY,
};

const DEFAULT_DISK_DIRECTORY: &str = "files";

/// Configuration for constructing an [`ObjectStorage`] backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case", deny_unknown_fields)]
pub enum ObjectStorageConfig {
    Disk {
        #[serde(default = "default_disk_directory")]
        directory: PathBuf,
    },
    Bucket {
        url: String,
        #[serde(default)]
        prefix: Option<ObjectKey>,
        #[serde(default)]
        options: BTreeMap<String, String>,
        #[serde(default = "default_multipart_max_concurrency")]
        multipart_max_concurrency: NonZeroUsize,
    },
}

fn default_disk_directory() -> PathBuf {
    PathBuf::from(DEFAULT_DISK_DIRECTORY)
}

fn default_multipart_max_concurrency() -> NonZeroUsize {
    DEFAULT_MULTIPART_MAX_CONCURRENCY
}

impl Default for ObjectStorageConfig {
    fn default() -> Self {
        Self::Disk {
            directory: default_disk_directory(),
        }
    }
}

impl ObjectStorageConfig {
    /// Resolves a relative disk storage directory against `base_dir`.
    pub fn resolve_relative_to(&mut self, base_dir: &Path) {
        if let Self::Disk { directory } = self
            && directory.is_relative()
        {
            *directory = base_dir.join(&*directory);
        }
    }

    /// Builds the configured [`ObjectStorage`] adapter.
    pub fn build(&self) -> Result<Arc<dyn ObjectStorage>, ObjectStorageError> {
        match self {
            Self::Disk { directory } => Ok(Arc::new(DiskObjectStorage::new(directory.clone()))),
            Self::Bucket {
                url,
                prefix,
                options,
                multipart_max_concurrency,
            } => {
                let url =
                    Url::parse(url).map_err(|error| ObjectStorageError::Storage(error.into()))?;

                let (store, base_path) = object_store::parse_url_opts(&url, options)
                    .map_err(|error| ObjectStorageError::Storage(error.into()))?;

                let mut store: Arc<dyn ObjectStore> = Arc::from(store);

                if !base_path.as_ref().is_empty() {
                    store = Arc::new(PrefixStore::new(store, base_path));
                }

                if let Some(prefix) = prefix {
                    store = Arc::new(PrefixStore::new(store, prefix.as_str()));
                }

                Ok(Arc::new(BucketObjectStorage::new(
                    store,
                    BucketObjectStorageConfig {
                        multipart_max_concurrency: *multipart_max_concurrency,
                    },
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_disk_paths() {
        let mut config = ObjectStorageConfig::Disk {
            directory: PathBuf::from("files"),
        };

        config.resolve_relative_to(Path::new("/srv/canopy"));

        assert_eq!(
            config,
            ObjectStorageConfig::Disk {
                directory: PathBuf::from("/srv/canopy/files"),
            }
        );

        let mut absolute = ObjectStorageConfig::Disk {
            directory: PathBuf::from("/var/lib/canopy/objects"),
        };

        absolute.resolve_relative_to(Path::new("/srv/canopy"));

        assert_eq!(
            absolute,
            ObjectStorageConfig::Disk {
                directory: PathBuf::from("/var/lib/canopy/objects"),
            }
        );
    }

    #[test]
    fn builds_disk_backend() {
        let dir = tempfile::tempdir().unwrap();

        let config = ObjectStorageConfig::Disk {
            directory: dir.path().to_path_buf(),
        };

        assert!(config.build().is_ok());
    }

    #[test]
    fn bucket_build_rejects_invalid_and_unsupported_urls() {
        for invalid_url in ["", "not-a-url", "ftp://example.com/bucket"] {
            let config = ObjectStorageConfig::Bucket {
                url: invalid_url.to_owned(),
                prefix: None,
                options: BTreeMap::new(),
                multipart_max_concurrency: DEFAULT_MULTIPART_MAX_CONCURRENCY,
            };

            assert!(config.build().is_err(), "{invalid_url}");
        }
    }
}
