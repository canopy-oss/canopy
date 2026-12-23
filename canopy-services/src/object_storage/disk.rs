use std::{io::ErrorKind, path::PathBuf};

use async_trait::async_trait;
use bytes::Bytes;
use futures::{StreamExt, TryStreamExt};
use serde::{Deserialize, Serialize};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
};
use uuid::Uuid;

use super::{ObjectKey, ObjectStorage, ObjectStorageError, ObjectStream};

const DEFAULT_CONTENT_TYPE: &str = "application/octet-stream";
const READ_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
struct ObjectMetadata {
    content_type: String,
}

/// Filesystem-backed [`ObjectStorage`] that maps key prefixes to directories under a root path.
#[derive(Debug, Clone)]
pub struct DiskObjectStorage {
    root: PathBuf,
}

impl DiskObjectStorage {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn data_path(&self, key: &ObjectKey) -> PathBuf {
        let mut path = self.root.clone();

        for segment in key.segments() {
            path.push(segment);
        }

        path
    }

    fn metadata_path(&self, data_path: &std::path::Path) -> PathBuf {
        let mut name = data_path
            .file_name()
            .expect("validated object key has a file name")
            .to_os_string();
        name.push(".meta.json");

        data_path.with_file_name(name)
    }

    fn temp_paths(&self, data_path: &std::path::Path) -> (PathBuf, PathBuf, PathBuf) {
        let dir = data_path
            .parent()
            .expect("object path always has a parent directory")
            .to_path_buf();
        let nonce = Uuid::new_v4();
        let file_name = data_path
            .file_name()
            .expect("validated object key has a file name")
            .to_string_lossy();
        let tmp_data = dir.join(format!(".{file_name}.{nonce}.tmp"));
        let tmp_meta = dir.join(format!(".{file_name}.{nonce}.meta.tmp"));

        (dir, tmp_data, tmp_meta)
    }

    async fn commit_temp_files(
        &self,
        tmp_data: &std::path::Path,
        tmp_meta: &std::path::Path,
        data_path: &std::path::Path,
        meta_path: &std::path::Path,
        content_type: String,
    ) -> Result<(), ObjectStorageError> {
        let metadata_bytes = serde_json::to_vec(&ObjectMetadata { content_type })
            .map_err(|error| ObjectStorageError::Storage(error.into()))?;

        if let Err(error) = fs::write(tmp_meta, &metadata_bytes).await {
            let _ = fs::remove_file(tmp_data).await;

            return Err(ObjectStorageError::Storage(error.into()));
        }

        if let Err(error) = fs::rename(tmp_data, data_path).await {
            let _ = fs::remove_file(tmp_data).await;
            let _ = fs::remove_file(tmp_meta).await;

            return Err(ObjectStorageError::Storage(error.into()));
        }

        if let Err(error) = fs::rename(tmp_meta, meta_path).await {
            let _ = fs::remove_file(tmp_meta).await;

            return Err(ObjectStorageError::Storage(error.into()));
        }

        Ok(())
    }
}

#[async_trait]
impl ObjectStorage for DiskObjectStorage {
    async fn put(
        &self,
        key: &ObjectKey,
        mut object: ObjectStream,
    ) -> Result<(), ObjectStorageError> {
        let data_path = self.data_path(key);
        let meta_path = self.metadata_path(&data_path);
        let (dir, tmp_data, tmp_meta) = self.temp_paths(&data_path);

        fs::create_dir_all(&dir)
            .await
            .map_err(|error| ObjectStorageError::Storage(error.into()))?;

        let mut file = fs::File::create(&tmp_data)
            .await
            .map_err(|error| ObjectStorageError::Storage(error.into()))?;

        loop {
            let chunk = match object.body.try_next().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(error) => {
                    drop(file);
                    let _ = fs::remove_file(&tmp_data).await;

                    return Err(error);
                }
            };

            if let Err(error) = file.write_all(&chunk).await {
                drop(file);
                let _ = fs::remove_file(&tmp_data).await;

                return Err(ObjectStorageError::Storage(error.into()));
            }
        }

        if let Err(error) = file.flush().await {
            drop(file);
            let _ = fs::remove_file(&tmp_data).await;

            return Err(ObjectStorageError::Storage(error.into()));
        }

        drop(file);

        self.commit_temp_files(
            &tmp_data,
            &tmp_meta,
            &data_path,
            &meta_path,
            object.content_type,
        )
        .await
    }

    async fn get(&self, key: &ObjectKey) -> Result<Option<ObjectStream>, ObjectStorageError> {
        let data_path = self.data_path(key);
        let meta_path = self.metadata_path(&data_path);

        let file = match fs::File::open(&data_path).await {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(ObjectStorageError::Storage(error.into())),
        };

        let content_length = file
            .metadata()
            .await
            .map_err(|error| ObjectStorageError::Storage(error.into()))?
            .len();

        let content_type = match fs::read(&meta_path).await {
            Ok(raw) => serde_json::from_slice::<ObjectMetadata>(&raw)
                .map(|meta| meta.content_type)
                .unwrap_or_else(|_| DEFAULT_CONTENT_TYPE.to_owned()),
            Err(error) if error.kind() == ErrorKind::NotFound => DEFAULT_CONTENT_TYPE.to_owned(),
            Err(error) => return Err(ObjectStorageError::Storage(error.into())),
        };

        let body = futures::stream::try_unfold(file, |mut file| async move {
            let mut buffer = vec![0u8; READ_CHUNK_SIZE];

            let bytes_read = file
                .read(&mut buffer)
                .await
                .map_err(|error| ObjectStorageError::Storage(error.into()))?;

            if bytes_read == 0 {
                return Ok(None);
            }

            buffer.truncate(bytes_read);

            Ok(Some((Bytes::from(buffer), file)))
        })
        .boxed();

        Ok(Some(ObjectStream::new(
            content_type,
            Some(content_length),
            body,
        )))
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStorageError> {
        let data_path = self.data_path(key);
        let meta_path = self.metadata_path(&data_path);

        for path in [data_path, meta_path] {
            match fs::remove_file(path).await {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(ObjectStorageError::Storage(error.into())),
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn put_get_overwrite_and_delete_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = DiskObjectStorage::new(dir.path().to_path_buf());
        let key: ObjectKey = "user-profiles/tenant-1/user-2".parse().unwrap();

        assert!(store.get(&key).await.unwrap().is_none());

        let multi_chunk = futures::stream::iter([
            Ok(Bytes::from_static(b"png-")),
            Ok(Bytes::from_static(b"bytes")),
        ])
        .boxed();

        store
            .put(&key, ObjectStream::new("image/png", None, multi_chunk))
            .await
            .unwrap();

        assert!(dir.path().join("user-profiles/tenant-1/user-2").exists());

        let stored = store.get(&key).await.unwrap().unwrap();

        assert_eq!(stored.content_type, "image/png");
        assert_eq!(stored.content_length, Some(9));
        assert_eq!(stored.collect_bytes().await.unwrap().as_ref(), b"png-bytes");

        store
            .put(
                &key,
                ObjectStream::from_bytes("image/webp", &b"webp-bytes"[..]),
            )
            .await
            .unwrap();

        let updated = store.get(&key).await.unwrap().unwrap();

        assert_eq!(updated.content_type, "image/webp");
        assert_eq!(updated.content_length, Some(10));
        assert_eq!(
            updated.collect_bytes().await.unwrap().as_ref(),
            b"webp-bytes"
        );

        store.delete(&key).await.unwrap();

        assert!(store.get(&key).await.unwrap().is_none());

        store.delete(&key).await.unwrap();
    }

    #[tokio::test]
    async fn put_cleans_up_temp_file_when_input_stream_exceeds_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = DiskObjectStorage::new(dir.path().to_path_buf());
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
