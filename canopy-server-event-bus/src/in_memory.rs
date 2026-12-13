//! In-process event bus implementation.

use std::{
    collections::HashMap,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

use async_trait::async_trait;
use canopy_protocol::TenantId;
use futures::Stream;
use tokio::sync::broadcast;
use tokio_stream::wrappers::{BroadcastStream, errors::BroadcastStreamRecvError};

use crate::{EventBus, EventBusError, EventBusMessage, EventSource, EventStream, EventStreamError};

/// Events buffered per channel before lagging subscribers receive [`EventStreamError::Lagged`].
const DEFAULT_CHANNEL_CAPACITY: usize = 256;

/// Configuration for [`LocalEventBus`].
#[derive(Debug, Clone)]
pub struct InMemoryEventBusConfig {
    pub channel_capacity: usize,
}

impl Default for InMemoryEventBusConfig {
    fn default() -> Self {
        Self {
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        }
    }
}

type ChannelKey = (TenantId, EventSource);
type ChannelMap = Arc<Mutex<HashMap<ChannelKey, broadcast::Sender<EventBusMessage>>>>;

/// In-process [`EventBus`] backed by per-`(TenantId, EventSource)` broadcast channels.
pub struct LocalEventBus {
    channels: ChannelMap,
    config: InMemoryEventBusConfig,
}

impl LocalEventBus {
    pub fn new(config: InMemoryEventBusConfig) -> Self {
        Self {
            channels: Arc::new(Mutex::new(HashMap::new())),
            config,
        }
    }

    #[cfg(test)]
    fn channel_count(&self) -> usize {
        self.channels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }
}

impl Default for LocalEventBus {
    fn default() -> Self {
        Self::new(InMemoryEventBusConfig::default())
    }
}

struct LocalEventStream {
    stream: Option<BroadcastStream<EventBusMessage>>,
    channels: ChannelMap,
    key: ChannelKey,
}

impl From<BroadcastStreamRecvError> for EventStreamError {
    fn from(value: BroadcastStreamRecvError) -> Self {
        match value {
            BroadcastStreamRecvError::Lagged(value) => Self::Lagged(value),
        }
    }
}

impl Stream for LocalEventStream {
    type Item = Result<EventBusMessage, EventStreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let Some(stream) = self.stream.as_mut() else {
            return Poll::Ready(None);
        };

        Pin::new(stream)
            .poll_next(cx)
            .map(|item| item.map(|result| result.map_err(Into::into)))
    }
}

impl Drop for LocalEventStream {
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

#[async_trait]
impl EventBus for LocalEventBus {
    async fn publish(
        &self,
        tenant_id: TenantId,
        event: EventBusMessage,
    ) -> Result<(), EventBusError> {
        let key = (tenant_id, event.event.source);

        let sender = {
            let channels = self
                .channels
                .lock()
                .unwrap_or_else(|error| error.into_inner());

            channels.get(&key).cloned()
        };

        if let Some(sender) = sender {
            let _ = sender.send(event);
        }

        Ok(())
    }

    async fn subscribe(
        &self,
        tenant_id: TenantId,
        source: EventSource,
    ) -> Result<EventStream, EventBusError> {
        let key = (tenant_id, source);

        let receiver = {
            let mut channels = self
                .channels
                .lock()
                .unwrap_or_else(|error| error.into_inner());

            channels
                .entry(key)
                .or_insert_with(|| broadcast::channel(self.config.channel_capacity).0)
                .subscribe()
        };

        Ok(Box::pin(LocalEventStream {
            stream: Some(BroadcastStream::new(receiver)),
            channels: self.channels.clone(),
            key,
        }))
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::PluginInstanceId;
    use futures::StreamExt;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn tenant_id() -> TenantId {
        TenantId::from(Uuid::from_u128(1))
    }

    fn source() -> EventSource {
        EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(10)),
        }
    }

    fn event(index: usize) -> EventBusMessage {
        EventBusMessage {
            event: crate::Event {
                name: "todo.created".into(),
                source: source(),
                payload: json!({ "index": index }),
            },
            access: crate::PluginPolicy::Public,
        }
    }

    #[tokio::test]
    async fn publish_without_subscribers_does_not_allocate_channels() {
        let bus = LocalEventBus::default();

        bus.publish(tenant_id(), event(0)).await.unwrap();

        assert_eq!(bus.channel_count(), 0);
    }

    #[tokio::test]
    async fn dropping_last_subscriber_prunes_channel() {
        let bus = LocalEventBus::default();
        let first = bus.subscribe(tenant_id(), source()).await.unwrap();
        let second = bus.subscribe(tenant_id(), source()).await.unwrap();

        assert_eq!(bus.channel_count(), 1);

        drop(first);

        assert_eq!(bus.channel_count(), 1);

        drop(second);

        assert_eq!(bus.channel_count(), 0);
    }

    #[tokio::test]
    async fn lagging_subscriber_reports_lagged_error() {
        let bus = LocalEventBus::new(InMemoryEventBusConfig {
            channel_capacity: 2,
        });

        let mut stream = bus.subscribe(tenant_id(), source()).await.unwrap();

        for index in 0..=2 {
            bus.publish(tenant_id(), event(index)).await.unwrap();
        }

        assert_eq!(stream.next().await, Some(Err(EventStreamError::Lagged(1))));
    }
}
