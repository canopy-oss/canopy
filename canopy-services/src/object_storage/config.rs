use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};

use object_store::{
    ObjectStore, ObjectStoreScheme, aws::AmazonS3Builder, azure::MicrosoftAzureBuilder,
    gcp::GoogleCloudStorageBuilder, prefix::PrefixStore,
};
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

                let (mut store, base_path) = build_bucket_store(&url, options)
                    .map_err(|error| ObjectStorageError::Storage(error.into()))?;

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

fn build_bucket_store(
    url: &Url,
    options: &BTreeMap<String, String>,
) -> Result<(Arc<dyn ObjectStore>, object_store::path::Path), object_store::Error> {
    let (scheme, path) = ObjectStoreScheme::parse(url)?;
    let base_path = object_store::path::Path::parse(path)?;

    let store: Arc<dyn ObjectStore> = match scheme {
        ObjectStoreScheme::AmazonS3 => {
            let mut builder = AmazonS3Builder::from_env().with_url(url.as_str());

            for (key, value) in options {
                if let Ok(config_key) = key.to_ascii_lowercase().parse() {
                    builder = builder.with_config(config_key, value);
                }
            }

            Arc::new(builder.build()?)
        }
        ObjectStoreScheme::GoogleCloudStorage => {
            let mut builder = GoogleCloudStorageBuilder::from_env().with_url(url.as_str());

            for (key, value) in options {
                if let Ok(config_key) = key.to_ascii_lowercase().parse() {
                    builder = builder.with_config(config_key, value);
                }
            }

            Arc::new(builder.build()?)
        }
        ObjectStoreScheme::MicrosoftAzure => {
            let mut builder = MicrosoftAzureBuilder::from_env().with_url(url.as_str());

            for (key, value) in options {
                if let Ok(config_key) = key.to_ascii_lowercase().parse() {
                    builder = builder.with_config(config_key, value);
                }
            }

            Arc::new(builder.build()?)
        }
        _ => {
            let (store, _) = object_store::parse_url_opts(url, options)?;

            Arc::from(store)
        }
    };

    Ok((store, base_path))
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

    #[test]
    fn bucket_build_accepts_s3_url_with_custom_endpoint_options() {
        let mut options = BTreeMap::new();
        options.insert("region".to_owned(), "us-east-1".to_owned());
        options.insert("endpoint".to_owned(), "http://s3:8333".to_owned());
        options.insert("allow_http".to_owned(), "true".to_owned());
        options.insert("AWS_ACCESS_KEY_ID".to_owned(), "canopy".to_owned());

        options.insert(
            "AWS_SECRET_ACCESS_KEY".to_owned(),
            "canopysecret".to_owned(),
        );

        let config = ObjectStorageConfig::Bucket {
            url: "s3://canopy-assets".to_owned(),
            prefix: Some("e2e".parse().unwrap()),
            options,
            multipart_max_concurrency: DEFAULT_MULTIPART_MAX_CONCURRENCY,
        };

        assert!(config.build().is_ok());
    }
}
