use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use canopy_plugin_registry::{PluginData, PluginFilePath, PluginIdentity, PluginSource};
use futures::StreamExt;
use tokio::{io::AsyncRead, sync::watch};

use crate::{
    PluginCache, PluginCacheError,
    storage::{PluginStorage, WriteTransaction},
};

type FillResult = Result<(), Arc<PluginCacheError>>;
type FillReceiver = watch::Receiver<Option<FillResult>>;

/// Fetches and commits missing plugins once per cache instance, sharing the result
/// with concurrent callers. Started fills continue if their callers are cancelled.
pub struct ReadThroughCache<Source, Store> {
    inner: Arc<CacheState<Source, Store>>,
}

struct CacheState<Source, Store> {
    source: Source,
    storage: Store,
    in_flight: Mutex<HashMap<PluginIdentity, FillReceiver>>,
}

// Removing the entry on drop also handles worker panics. Dropping the last
// sender wakes waiters even when the worker could not publish a result.
struct FillCompletion<Source, Store> {
    state: Arc<CacheState<Source, Store>>,
    plugin: PluginIdentity,
    sender: watch::Sender<Option<FillResult>>,
    result: Option<FillResult>,
}

impl<Source, Store> Drop for FillCompletion<Source, Store> {
    fn drop(&mut self) {
        self.state
            .in_flight
            .lock()
            .expect("in-flight map poisoned")
            .remove(&self.plugin);

        // Clear the entry before waking callers so a retry can start immediately.
        if let Some(result) = self.result.take() {
            self.sender.send_replace(Some(result));
        }
    }
}

impl<Source, Store> ReadThroughCache<Source, Store>
where
    Source: PluginSource + 'static,
    Store: PluginStorage + 'static,
{
    pub fn new(source: Source, storage: Store) -> Self {
        Self {
            inner: Arc::new(CacheState {
                source,
                storage,
                in_flight: Mutex::new(HashMap::new()),
            }),
        }
    }

    async fn ensure_cached(&self, plugin: &PluginIdentity) -> Result<(), PluginCacheError> {
        if self.inner.storage.has(plugin).await? {
            return Ok(());
        }

        let (mut receiver, completion) = {
            let mut in_flight = self.inner.in_flight.lock().expect("in-flight map poisoned");

            if let Some(receiver) = in_flight.get(plugin) {
                (receiver.clone(), None)
            } else {
                let (sender, receiver) = watch::channel(None);

                in_flight.insert(plugin.clone(), receiver.clone());

                let completion = FillCompletion {
                    state: Arc::clone(&self.inner),
                    plugin: plugin.clone(),
                    sender,
                    result: None,
                };

                (receiver, Some(completion))
            }
        };

        if let Some(mut completion) = completion {
            tokio::spawn(async move {
                let result = completion.state.fill(&completion.plugin).await;

                completion.result = Some(result.map_err(Arc::new));

                drop(completion);
            });
        }

        loop {
            let result = receiver.borrow_and_update().clone();

            if let Some(result) = result {
                return result.map_err(|error| match error.as_ref() {
                    PluginCacheError::PluginUnavailable => PluginCacheError::PluginUnavailable,
                    PluginCacheError::ProviderError(_) => {
                        PluginCacheError::ProviderError(anyhow::Error::new(error))
                    }
                });
            }

            receiver.changed().await.map_err(|_| {
                PluginCacheError::ProviderError(anyhow::anyhow!(
                    "plugin cache worker stopped before completing"
                ))
            })?;
        }
    }
}

impl<Source, Store> CacheState<Source, Store>
where
    Source: PluginSource,
    Store: PluginStorage,
{
    async fn fill(&self, identity: &PluginIdentity) -> Result<(), PluginCacheError> {
        // A previous fill may have finished after the caller's initial check.
        if self.storage.has(identity).await? {
            return Ok(());
        }

        let PluginData { mut files, .. } = self.source.fetch(identity).await?;

        let transaction = self.storage.start_write(identity).await?;

        while let Some(file) = files.next().await.transpose()? {
            transaction.write(file.reader, &file.path).await?;
        }

        transaction.commit().await?;

        Ok(())
    }
}

#[async_trait]
impl<Source, Store> PluginCache for ReadThroughCache<Source, Store>
where
    Source: PluginSource + 'static,
    Store: PluginStorage + 'static,
{
    async fn open(
        &self,
        plugin: &PluginIdentity,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginCacheError> {
        self.ensure_cached(plugin).await?;

        Ok(self.inner.storage.open(plugin, path).await?)
    }
}

#[cfg(all(test, feature = "mock"))]
mod tests;
