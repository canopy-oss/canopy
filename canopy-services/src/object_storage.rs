use async_trait::async_trait;

mod bucket;
mod config;
mod disk;
mod key;
mod stream;

pub use bucket::{BucketObjectStorage, BucketObjectStorageConfig};
pub use config::ObjectStorageConfig;
pub use disk::DiskObjectStorage;
pub use key::{InvalidObjectKey, ObjectKey};
pub use stream::{ObjectByteStream, ObjectStream};

#[derive(Debug, thiserror::Error)]
pub enum ObjectStorageError {
    #[error("object exceeds maximum size of {max_bytes} bytes")]
    TooLarge { max_bytes: u64 },
    #[error("object storage error: {0}")]
    Storage(#[source] anyhow::Error),
}

#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait ObjectStorage: Send + Sync {
    /// Streams `object` into storage at `key`, overwriting any existing object.
    async fn put(&self, key: &ObjectKey, object: ObjectStream) -> Result<(), ObjectStorageError>;

    /// Opens a streaming read of the stored object at `key`.
    async fn get(&self, key: &ObjectKey) -> Result<Option<ObjectStream>, ObjectStorageError>;

    /// Deletes the stored object at `key`.
    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStorageError>;
}
