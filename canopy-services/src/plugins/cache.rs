use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use canopy_protocol::{PluginDigest, PluginFilePath};
use futures::TryStreamExt;
use tokio::{io::AsyncRead, sync::watch};
use tokio_util::io::StreamReader;
use tracing::Instrument;

use crate::object_storage::{ObjectKey, ObjectStorage};

use super::{
    PluginDataCache, PluginDataCacheError,
    archive::{MAX_COMPRESSED_ARCHIVE_BYTES, StagedArchive, spawn_dist_file_unpacker},
    plugin_archive_key,
    storage::{PluginCacheStorage, PluginCacheStorageError, WriteTransaction},
};

type FillResult = Result<(), Arc<PluginDataCacheError>>;
type FillReceiver = watch::Receiver<Option<FillResult>>;

/// Read-through [`PluginDataCache`] streaming raw npm `.tgz` packages from [`ObjectStorage`]
/// and unpacking their `package/dist/files/*` entries into a local [`PluginCacheStorage`] on
/// demand, deduplicating concurrent fills.
pub struct ReadThroughPluginDataCache<Store> {
    inner: Arc<CacheState<Store>>,
}

struct CacheState<Store> {
    object_storage: Arc<dyn ObjectStorage>,
    prefix: ObjectKey,
    storage: Store,
    in_flight: Mutex<HashMap<PluginDigest, FillReceiver>>,
}

struct FillCompletion<Store> {
    state: Arc<CacheState<Store>>,
    digest: PluginDigest,
    sender: watch::Sender<Option<FillResult>>,
    result: Option<FillResult>,
}

impl<Store> Drop for FillCompletion<Store> {
    fn drop(&mut self) {
        self.state
            .in_flight
            .lock()
            .expect("in-flight map poisoned")
            .remove(&self.digest);

        if let Some(result) = self.result.take() {
            self.sender.send_replace(Some(result));
        }
    }
}

impl<Store> ReadThroughPluginDataCache<Store>
where
    Store: PluginCacheStorage + 'static,
{
    pub fn new(object_storage: Arc<dyn ObjectStorage>, prefix: ObjectKey, storage: Store) -> Self {
        Self {
            inner: Arc::new(CacheState {
                object_storage,
                prefix,
                storage,
                in_flight: Mutex::new(HashMap::new()),
            }),
        }
    }

    async fn ensure_cached(&self, digest: &PluginDigest) -> Result<(), PluginDataCacheError> {
        if self.inner.storage.has(digest).await? {
            return Ok(());
        }

        let (mut receiver, completion) = {
            let mut in_flight = self.inner.in_flight.lock().expect("in-flight map poisoned");

            if let Some(receiver) = in_flight.get(digest) {
                (receiver.clone(), None)
            } else {
                let (sender, receiver) = watch::channel(None);

                in_flight.insert(digest.clone(), receiver.clone());

                let completion = FillCompletion {
                    state: Arc::clone(&self.inner),
                    digest: digest.clone(),
                    sender,
                    result: None,
                };

                (receiver, Some(completion))
            }
        };

        if let Some(mut completion) = completion {
            let fill_span = tracing::info_span!(
                parent: None,
                "plugin_cache_fill",
                digest = %completion.digest,
            );

            fill_span.follows_from(tracing::Span::current());

            tokio::spawn(
                async move {
                    let started = std::time::Instant::now();
                    let result = completion.state.fill(&completion.digest).await;

                    if result.is_ok() {
                        tracing::debug!(
                            duration_ms = started.elapsed().as_millis() as u64,
                            "plugin cache populated"
                        );
                    }

                    completion.result = Some(result.map_err(Arc::new));

                    drop(completion);
                }
                .instrument(fill_span),
            );
        }

        loop {
            let result = receiver.borrow_and_update().clone();

            if let Some(result) = result {
                return result.map_err(|error| match error.as_ref() {
                    PluginDataCacheError::PluginUnavailable => {
                        PluginDataCacheError::PluginUnavailable
                    }
                    PluginDataCacheError::ProviderError(_) => {
                        PluginDataCacheError::ProviderError(anyhow::Error::new(error))
                    }
                });
            }

            receiver.changed().await.map_err(|_| {
                PluginDataCacheError::ProviderError(anyhow::anyhow!(
                    "plugin cache worker stopped before completing"
                ))
            })?;
        }
    }
}

impl<Store> CacheState<Store>
where
    Store: PluginCacheStorage,
{
    async fn fill(&self, digest: &PluginDigest) -> Result<(), PluginDataCacheError> {
        if self.storage.has(digest).await? {
            return Ok(());
        }

        let key = plugin_archive_key(&self.prefix, digest);

        let stream = self
            .object_storage
            .get(&key)
            .await
            .map_err(|error| PluginDataCacheError::ProviderError(error.into()))?
            .ok_or(PluginDataCacheError::PluginUnavailable)?;

        let byte_stream = stream
            .body
            .map_err(|error| std::io::Error::other(error.to_string()));

        let reader = StreamReader::new(byte_stream);
        let staged = StagedArchive::from_reader(reader, MAX_COMPRESSED_ARCHIVE_BYTES).await?;

        staged.verify_digest(digest)?;

        let file = staged.open_std()?;
        let transaction = self.storage.start_write(digest).await?;
        let (mut entries, unpack_task) = spawn_dist_file_unpacker(file);
        let mut write_err: Option<PluginCacheStorageError> = None;

        while let Some(entry) = entries.recv().await {
            if let Err(error) = transaction.write(entry.reader, &entry.path).await {
                write_err = Some(error);
                break;
            }
        }

        drop(entries);

        let unpack_result = unpack_task
            .await
            .map_err(|error| PluginDataCacheError::ProviderError(error.into()))?;

        unpack_result?;

        if let Some(error) = write_err {
            return Err(error.into());
        }

        transaction.commit().await?;

        Ok(())
    }
}

#[async_trait]
impl<Store> PluginDataCache for ReadThroughPluginDataCache<Store>
where
    Store: PluginCacheStorage + 'static,
{
    #[tracing::instrument(skip_all, level = "debug", fields(%digest, %path))]
    async fn open(
        &self,
        digest: &PluginDigest,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginDataCacheError> {
        for _ in 0..2 {
            self.ensure_cached(digest).await?;

            if let Some(reader) = self.inner.storage.open(digest, path).await? {
                return Ok(Some(reader));
            }

            if self.inner.storage.has(digest).await? {
                return Ok(None);
            }
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests;
