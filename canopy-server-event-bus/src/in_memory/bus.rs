//! Generic in-process broadcast pub/sub bus parameterized by key and message types.

use std::{
    collections::HashMap,
    hash::Hash,
    num::NonZeroUsize,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

use futures::Stream;
use tokio::sync::broadcast;
use tokio_stream::wrappers::{BroadcastStream, errors::BroadcastStreamRecvError};

use crate::EventStreamError;

type ChannelMap<K, M> = Arc<Mutex<HashMap<K, broadcast::Sender<M>>>>;

/// Generic in-process broadcast pub/sub bus with automatic empty-channel pruning.
pub(super) struct LocalBus<K, M> {
    channels: ChannelMap<K, M>,
    channel_capacity: NonZeroUsize,
}

impl<K, M> Clone for LocalBus<K, M> {
    fn clone(&self) -> Self {
        Self {
            channels: Arc::clone(&self.channels),
            channel_capacity: self.channel_capacity,
        }
    }
}

impl<K, M> LocalBus<K, M>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    M: Clone + Send + 'static,
{
    /// Creates a new in-process bus with per-channel buffer `channel_capacity`.
    pub(super) fn new(channel_capacity: NonZeroUsize) -> Self {
        Self {
            channels: Arc::new(Mutex::new(HashMap::new())),
            channel_capacity,
        }
    }

    /// Publishes `message` to all active subscribers of `key` without allocating an unused channel.
    pub(super) fn publish(&self, key: &K, message: M) {
        let sender = {
            let channels = self
                .channels
                .lock()
                .unwrap_or_else(|error| error.into_inner());

            channels.get(key).cloned()
        };

        if let Some(sender) = sender {
            let _ = sender.send(message);
        }
    }

    /// Subscribes to `key`. When `ignore_lagged` is true, dropped burst frames are skipped.
    pub(super) fn subscribe(&self, key: K, ignore_lagged: bool) -> LocalBusStream<K, M> {
        let receiver = {
            let mut channels = self
                .channels
                .lock()
                .unwrap_or_else(|error| error.into_inner());

            channels
                .entry(key.clone())
                .or_insert_with(|| broadcast::channel(self.channel_capacity.get()).0)
                .subscribe()
        };

        LocalBusStream {
            stream: Some(BroadcastStream::new(receiver)),
            channels: Arc::clone(&self.channels),
            key,
            ignore_lagged,
        }
    }

    /// Returns the number of currently active channels with at least one subscriber.
    #[cfg(test)]
    pub(super) fn channel_count(&self) -> usize {
        self.channels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }
}

/// Active subscription stream returned by [`LocalBus::subscribe`].
pub(super) struct LocalBusStream<K, M>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    M: Clone + Send + 'static,
{
    stream: Option<BroadcastStream<M>>,
    channels: ChannelMap<K, M>,
    key: K,
    ignore_lagged: bool,
}

impl<K, M> Unpin for LocalBusStream<K, M>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    M: Clone + Send + 'static,
{
}

impl<K, M> Stream for LocalBusStream<K, M>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    M: Clone + Send + 'static,
{
    type Item = Result<M, EventStreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            let Some(stream) = self.stream.as_mut() else {
                return Poll::Ready(None);
            };

            match Pin::new(stream).poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(Ok(item))) => return Poll::Ready(Some(Ok(item))),
                Poll::Ready(Some(Err(BroadcastStreamRecvError::Lagged(_))))
                    if self.ignore_lagged =>
                {
                    continue;
                }
                Poll::Ready(Some(Err(error))) => return Poll::Ready(Some(Err(error.into()))),
            }
        }
    }
}

impl<K, M> Drop for LocalBusStream<K, M>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    M: Clone + Send + 'static,
{
    fn drop(&mut self) {
        self.stream.take();

        let mut channels = self
            .channels
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        if channels
            .get(&self.key)
            .is_some_and(|sender| sender.receiver_count() == 0)
        {
            channels.remove(&self.key);
        }
    }
}
