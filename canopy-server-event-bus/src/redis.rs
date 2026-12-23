//! Redis RESP3 Pub/Sub event bus implementation.

use std::{
    collections::hash_map::Entry,
    num::NonZeroUsize,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use async_trait::async_trait;
use canopy_protocol::TenantId;
use futures::Stream;
use redis::{
    AsyncCommands, Client,
    aio::{ConnectionManager, ConnectionManagerConfig},
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_stream::wrappers::BroadcastStream;

use crate::{EventBus, EventBusError, EventBusMessage, EventSource, EventStream, EventStreamError};

mod channel;
mod channel_map;
mod channel_prefix;
mod url;
mod wire_message;

pub use channel::RedisBusChannel;
pub use channel_prefix::{ChannelPrefix, DEFAULT_CHANNEL_PREFIX, InvalidChannelPrefix};
pub use url::{InvalidRedisUrl, RedisUrl};

use channel_map::ChannelMap;
use wire_message::WireMessage;

/// Default local buffer capacity per subscribed channel.
pub const DEFAULT_CHANNEL_CAPACITY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

fn default_channel_capacity() -> NonZeroUsize {
    DEFAULT_CHANNEL_CAPACITY
}

/// Configuration for [`RedisEventBus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedisEventBusConfig {
    pub url: RedisUrl,
    #[serde(default)]
    pub channel_prefix: ChannelPrefix,
    #[serde(default = "default_channel_capacity")]
    pub channel_capacity: NonZeroUsize,
}

impl RedisEventBusConfig {
    /// Creates a configuration for `url` using the default prefix and channel capacity.
    pub fn new(url: RedisUrl) -> Self {
        Self {
            url,
            channel_prefix: ChannelPrefix::default(),
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        }
    }
}

enum Command {
    Subscribe {
        channel: RedisBusChannel,
        reply: oneshot::Sender<Result<broadcast::Receiver<EventBusMessage>, EventBusError>>,
    },
    Unsubscribe {
        channel: RedisBusChannel,
    },
}

/// Redis RESP3 Pub/Sub [`EventBus`] backed by a multiplexed [`ConnectionManager`].
#[derive(Clone)]
pub struct RedisEventBus {
    connection: ConnectionManager,
    commands: mpsc::UnboundedSender<Command>,
    channel_prefix: ChannelPrefix,
}

impl RedisEventBus {
    /// Connects to Redis over RESP3 and initializes the event bus.
    pub async fn connect(config: RedisEventBusConfig) -> Result<Self, EventBusError> {
        let client = Client::open(config.url.to_resp3_connection_info())
            .map_err(|error| EventBusError::InternalError(error.into()))?;

        let channels = Arc::new(ChannelMap::default());
        let push_channels = channels.clone();

        let manager_config = ConnectionManagerConfig::new().set_push_sender(move |push| {
            push_channels.handle_push(push);

            Ok::<(), ()>(())
        });

        let connection = client
            .get_connection_manager_with_config(manager_config)
            .await
            .map_err(|error| EventBusError::InternalError(error.into()))?;

        let (commands, command_rx) = mpsc::unbounded_channel();

        tokio::spawn(run_subscription_loop(
            connection.clone(),
            channels,
            config.channel_capacity,
            command_rx,
        ));

        Ok(Self {
            connection,
            commands,
            channel_prefix: config.channel_prefix,
        })
    }

    /// Returns a clone of the underlying multiplexed [`ConnectionManager`].
    pub fn connection(&self) -> ConnectionManager {
        self.connection.clone()
    }
}

#[cfg_attr(test, mockall::automock)]
#[async_trait]
trait SubscriptionTransport: Send + Sync {
    async fn subscribe(&mut self, channel: &RedisBusChannel) -> Result<(), EventBusError>;

    async fn unsubscribe(&mut self, channel: &RedisBusChannel) -> Result<(), EventBusError>;
}

#[async_trait]
impl SubscriptionTransport for ConnectionManager {
    async fn subscribe(&mut self, channel: &RedisBusChannel) -> Result<(), EventBusError> {
        ConnectionManager::subscribe(self, channel)
            .await
            .map_err(|error| EventBusError::InternalError(error.into()))
    }

    async fn unsubscribe(&mut self, channel: &RedisBusChannel) -> Result<(), EventBusError> {
        ConnectionManager::unsubscribe(self, channel)
            .await
            .map_err(|error| EventBusError::InternalError(error.into()))
    }
}

async fn run_subscription_loop<T: SubscriptionTransport>(
    mut connection: T,
    channels: Arc<ChannelMap>,
    channel_capacity: NonZeroUsize,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    while let Some(command) = commands.recv().await {
        match command {
            Command::Subscribe { channel, reply } => {
                let receiver = {
                    let mut map = channels.lock();

                    if let Some(sender) = map.get(&channel) {
                        let _ = reply.send(Ok(sender.subscribe()));

                        continue;
                    }

                    let (sender, receiver) = broadcast::channel(channel_capacity.get());

                    map.insert(channel.clone(), sender);

                    receiver
                };

                match connection.subscribe(&channel).await {
                    Ok(()) => {
                        let _ = reply.send(Ok(receiver));
                    }

                    Err(error) => {
                        channels.lock().remove(&channel);

                        let _ = reply.send(Err(error));
                    }
                }
            }

            Command::Unsubscribe { channel } => {
                let removed = match channels.lock().entry(channel) {
                    Entry::Occupied(entry) if entry.get().receiver_count() == 0 => {
                        Some(entry.remove_entry().0)
                    }
                    _ => None,
                };

                if let Some(channel) = removed
                    && let Err(error) = connection.unsubscribe(&channel).await
                {
                    tracing::warn!(%error, "redis pub/sub unsubscribe failed");
                }
            }
        }
    }
}

struct RedisEventStream {
    stream: Option<BroadcastStream<EventBusMessage>>,
    commands: mpsc::UnboundedSender<Command>,
    channel: RedisBusChannel,
}

impl Stream for RedisEventStream {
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

impl Drop for RedisEventStream {
    fn drop(&mut self) {
        self.stream.take();

        let _ = self.commands.send(Command::Unsubscribe {
            channel: self.channel.clone(),
        });
    }
}

#[async_trait]
impl EventBus for RedisEventBus {
    async fn publish(
        &self,
        tenant_id: TenantId,
        message: EventBusMessage,
    ) -> Result<(), EventBusError> {
        let channel = RedisBusChannel::new(&self.channel_prefix, tenant_id, message.event.source);

        let payload = Vec::try_from(WireMessage::from(message))
            .map_err(|error| EventBusError::InternalError(error.into()))?;

        let _: usize = self
            .connection
            .clone()
            .publish(&channel, payload)
            .await
            .map_err(|error| EventBusError::InternalError(error.into()))?;

        Ok(())
    }

    async fn subscribe(
        &self,
        tenant_id: TenantId,
        source: EventSource,
    ) -> Result<EventStream, EventBusError> {
        let channel = RedisBusChannel::new(&self.channel_prefix, tenant_id, source);
        let (reply_tx, reply_rx) = oneshot::channel();

        self.commands
            .send(Command::Subscribe {
                channel: channel.clone(),
                reply: reply_tx,
            })
            .map_err(|_| {
                EventBusError::InternalError(anyhow::anyhow!("redis subscription worker stopped"))
            })?;

        let receiver = reply_rx.await.map_err(|_| {
            EventBusError::InternalError(anyhow::anyhow!("redis subscription worker stopped"))
        })??;

        Ok(Box::pin(RedisEventStream {
            stream: Some(BroadcastStream::new(receiver)),
            commands: self.commands.clone(),
            channel,
        }))
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::PluginInstanceId;
    use mockall::predicate::eq;
    use uuid::Uuid;

    use super::*;

    fn sample_channel(id: u128) -> RedisBusChannel {
        let tenant = TenantId::from(Uuid::from_u128(1));
        let source = EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(id)),
        };

        RedisBusChannel::new(&ChannelPrefix::default(), tenant, source)
    }

    async fn subscribe_channel(
        commands: &mpsc::UnboundedSender<Command>,
        channel: &RedisBusChannel,
    ) -> Result<RedisEventStream, EventBusError> {
        let (reply_tx, reply_rx) = oneshot::channel();

        commands
            .send(Command::Subscribe {
                channel: channel.clone(),
                reply: reply_tx,
            })
            .unwrap();

        let receiver = reply_rx.await.unwrap()?;

        Ok(RedisEventStream {
            stream: Some(BroadcastStream::new(receiver)),
            commands: commands.clone(),
            channel: channel.clone(),
        })
    }

    #[tokio::test]
    async fn deduplicates_local_subscriptions_and_unsubscribes_only_when_last_drops() {
        let channel = sample_channel(10);
        let channels = Arc::new(ChannelMap::default());
        let mut transport = MockSubscriptionTransport::new();

        transport
            .expect_subscribe()
            .with(eq(channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_unsubscribe()
            .with(eq(channel.clone()))
            .once()
            .returning(|_| Ok(()));

        let (commands, command_rx) = mpsc::unbounded_channel();

        let worker = tokio::spawn(run_subscription_loop(
            transport,
            channels.clone(),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let first = subscribe_channel(&commands, &channel).await.unwrap();
        let second = subscribe_channel(&commands, &channel).await.unwrap();

        assert_eq!(channels.lock().len(), 1);

        drop(first);

        // Process the first unsubscribe command via a follow-up subscribe on the same channel.
        let third = subscribe_channel(&commands, &channel).await.unwrap();

        assert_eq!(channels.lock().len(), 1);

        drop(second);
        drop(third);
        drop(commands);

        worker.await.unwrap();

        assert!(channels.lock().is_empty());
    }

    #[tokio::test]
    async fn rapid_resubscribe_before_unsubscribe_skips_redis_unsubscribe() {
        let channel = sample_channel(10);
        let channels = Arc::new(ChannelMap::default());
        let mut transport = MockSubscriptionTransport::new();

        transport
            .expect_subscribe()
            .with(eq(channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_unsubscribe()
            .with(eq(channel.clone()))
            .once()
            .returning(|_| Ok(()));

        let (commands, command_rx) = mpsc::unbounded_channel();

        let worker = tokio::spawn(run_subscription_loop(
            transport,
            channels.clone(),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let first = subscribe_channel(&commands, &channel).await.unwrap();

        // Queue a resubscribe ahead of the drop's unsubscribe by creating a second receiver
        // before the worker processes the unsubscribe, then dropping the first.
        let (reply_tx, reply_rx) = oneshot::channel();

        commands
            .send(Command::Subscribe {
                channel: channel.clone(),
                reply: reply_tx,
            })
            .unwrap();

        drop(first);

        let receiver = reply_rx.await.unwrap().unwrap();
        let second = RedisEventStream {
            stream: Some(BroadcastStream::new(receiver)),
            commands: commands.clone(),
            channel: channel.clone(),
        };

        assert_eq!(channels.lock().len(), 1);

        drop(second);
        drop(commands);

        worker.await.unwrap();

        assert!(channels.lock().is_empty());
    }

    #[tokio::test]
    async fn subscribe_failure_removes_channel_from_map_and_returns_error() {
        let channel = sample_channel(10);
        let channels = Arc::new(ChannelMap::default());
        let mut transport = MockSubscriptionTransport::new();

        transport
            .expect_subscribe()
            .with(eq(channel.clone()))
            .once()
            .returning(|_| Err(EventBusError::InternalError(anyhow::anyhow!("redis down"))));

        let (commands, command_rx) = mpsc::unbounded_channel();

        let worker = tokio::spawn(run_subscription_loop(
            transport,
            channels.clone(),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        assert!(subscribe_channel(&commands, &channel).await.is_err());
        assert!(channels.lock().is_empty());

        drop(commands);

        worker.await.unwrap();
    }

    #[tokio::test]
    async fn unsubscribe_failure_keeps_worker_alive_for_subsequent_subscriptions() {
        let channel_a = sample_channel(10);
        let channel_b = sample_channel(11);
        let channels = Arc::new(ChannelMap::default());
        let mut transport = MockSubscriptionTransport::new();

        transport
            .expect_subscribe()
            .with(eq(channel_a.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_unsubscribe()
            .with(eq(channel_a.clone()))
            .once()
            .returning(|_| Err(EventBusError::InternalError(anyhow::anyhow!("timeout"))));

        transport
            .expect_subscribe()
            .with(eq(channel_b.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_unsubscribe()
            .with(eq(channel_b.clone()))
            .once()
            .returning(|_| Ok(()));

        let (commands, command_rx) = mpsc::unbounded_channel();

        let worker = tokio::spawn(run_subscription_loop(
            transport,
            channels.clone(),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let stream_a = subscribe_channel(&commands, &channel_a).await.unwrap();

        drop(stream_a);

        let stream_b = subscribe_channel(&commands, &channel_b).await.unwrap();

        assert_eq!(channels.lock().len(), 1);

        drop(stream_b);
        drop(commands);

        worker.await.unwrap();

        assert!(channels.lock().is_empty());
    }
}
