use std::{num::NonZeroUsize, sync::Arc};

use async_trait::async_trait;
use futures::{StreamExt, TryStreamExt};
use object_store::{
    Attribute, Attributes, ObjectStore, PutMultipartOptions, WriteMultipart, path::Path,
};
use serde::{Deserialize, Serialize};

use super::{ObjectKey, ObjectStorage, ObjectStorageError, ObjectStream};

const DEFAULT_CONTENT_TYPE: &str = "application/octet-stream";
pub(super) const DEFAULT_MULTIPART_MAX_CONCURRENCY: NonZeroUsize = NonZeroUsize::new(2).unwrap();

/// Configuration for [`BucketObjectStorage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BucketObjectStorageConfig {
    /// Maximum number of concurrent multipart upload parts in flight.
    pub multipart_max_concurrency: NonZeroUsize,
}

impl Default for BucketObjectStorageConfig {
    fn default() -> Self {
        Self {
            multipart_max_concurrency: DEFAULT_MULTIPART_MAX_CONCURRENCY,
        }
    }
}

/// Cloud-bucket-backed [`ObjectStorage`] supporting S3, GCS, Azure, and compatible stores.
#[derive(Debug, Clone)]
pub struct BucketObjectStorage {
    store: Arc<dyn ObjectStore>,
    config: BucketObjectStorageConfig,
}

impl BucketObjectStorage {
    pub fn new(store: Arc<dyn ObjectStore>, config: BucketObjectStorageConfig) -> Self {
        Self { store, config }
    }
}

#[async_trait]
impl ObjectStorage for BucketObjectStorage {
    async fn put(
        &self,
        key: &ObjectKey,
        mut object: ObjectStream,
    ) -> Result<(), ObjectStorageError> {
        let path = Path::from(key.as_str());
        let mut attributes = Attributes::new();
        attributes.insert(Attribute::ContentType, object.content_type.into());

        let multipart_options = PutMultipartOptions {
            attributes,
            ..Default::default()
        };

        let upload = self
            .store
            .put_multipart_opts(&path, multipart_options)
            .await
            .map_err(|error| ObjectStorageError::Storage(error.into()))?;

        let mut writer = WriteMultipart::new(upload);

        loop {
            let chunk = match object.body.try_next().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(error) => {
                    let _ = writer.abort().await;

                    return Err(error);
                }
            };

            if let Err(error) = writer
                .wait_for_capacity(self.config.multipart_max_concurrency.get())
                .await
            {
                let _ = writer.abort().await;

                return Err(ObjectStorageError::Storage(error.into()));
            }

            writer.put(chunk);
        }

        writer
            .finish()
            .await
            .map_err(|error| ObjectStorageError::Storage(error.into()))?;

        Ok(())
    }

    async fn get(&self, key: &ObjectKey) -> Result<Option<ObjectStream>, ObjectStorageError> {
        let path = Path::from(key.as_str());

        let result = match self.store.get(&path).await {
            Ok(result) => result,
            Err(object_store::Error::NotFound { .. }) => return Ok(None),
            Err(error) => return Err(ObjectStorageError::Storage(error.into())),
        };

        let content_length = Some(result.meta.size);

        let content_type = result
            .attributes
            .get(&Attribute::ContentType)
            .map(|value| value.to_string())
            .unwrap_or_else(|| DEFAULT_CONTENT_TYPE.to_owned());

        let body = result
            .into_stream()
            .map_err(|error| ObjectStorageError::Storage(error.into()))
            .boxed();

        Ok(Some(ObjectStream::new(content_type, content_length, body)))
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStorageError> {
        let path = Path::from(key.as_str());

        match self.store.delete(&path).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(error) => Err(ObjectStorageError::Storage(error.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use object_store::{memory::InMemory, prefix::PrefixStore};

    use super::*;

    #[tokio::test]
    async fn put_get_overwrite_and_delete_round_trip_with_prefix_store() {
        let backing: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let prefixed = Arc::new(PrefixStore::new(backing.clone(), "canopy"));
        let store = BucketObjectStorage::new(prefixed, BucketObjectStorageConfig::default());
        let key: ObjectKey = "user-profiles/tenant-1/user-2".parse().unwrap();

        assert!(store.get(&key).await.unwrap().is_none());

        let multi_chunk = futures::stream::iter([
            Ok(Bytes::from_static(b"jpeg-")),
            Ok(Bytes::from_static(b"bytes")),
        ])
        .boxed();

        store
            .put(&key, ObjectStream::new("image/jpeg", None, multi_chunk))
            .await
            .unwrap();

        let expected_path = Path::from("canopy/user-profiles/tenant-1/user-2");

        assert!(backing.get(&expected_path).await.is_ok());

        let stored = store.get(&key).await.unwrap().unwrap();

        assert_eq!(stored.content_type, "image/jpeg");
        assert_eq!(stored.content_length, Some(10));

        assert_eq!(
            stored.collect_bytes().await.unwrap().as_ref(),
            b"jpeg-bytes"
        );

        store
            .put(
                &key,
                ObjectStream::from_bytes("image/png", &b"png-bytes"[..]),
            )
            .await
            .unwrap();

        let updated = store.get(&key).await.unwrap().unwrap();

        assert_eq!(updated.content_type, "image/png");
        assert_eq!(updated.content_length, Some(9));

        assert_eq!(
            updated.collect_bytes().await.unwrap().as_ref(),
            b"png-bytes"
        );

        store.delete(&key).await.unwrap();

        assert!(store.get(&key).await.unwrap().is_none());

        store.delete(&key).await.unwrap();
    }

    #[tokio::test]
    async fn put_aborts_multipart_upload_when_input_stream_exceeds_limit() {
        let backing = Arc::new(InMemory::new());
        let store = BucketObjectStorage::new(backing, BucketObjectStorageConfig::default());
        let key: ObjectKey = "user-profiles/tenant-1/failed".parse().unwrap();

        let oversized = ObjectStream::new(
            "image/png",
            None,
            futures::stream::iter([
                Ok(Bytes::from_static(b"partial-")),
                Ok(Bytes::from_static(b"too-much")),
            ])
            .boxed(),
        )
        .with_max_bytes(10);

        let result = store.put(&key, oversized).await;

        assert!(matches!(
            result,
            Err(ObjectStorageError::TooLarge { max_bytes: 10 })
        ));

        assert!(store.get(&key).await.unwrap().is_none());
    }
}
