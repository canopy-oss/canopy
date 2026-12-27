//! Redis RESP3 Pub/Sub adapters for [`EventBus`] and [`LiveObjectBus`].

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
use tokio_stream::wrappers::{BroadcastStream, errors::BroadcastStreamRecvError};
use tracing::Instrument;

use crate::{
    EventBus, EventBusError, EventBusMessage, EventSource, EventStream, EventStreamError,
    LiveObjectBus, LiveObjectBusError, LiveObjectBusMessage, LiveObjectChannel, LiveObjectStream,
};

mod channel;
mod channel_map;
mod channel_prefix;
mod live_channel;
mod url;
mod wire_message;

pub use channel::RedisBusChannel;
pub use channel_prefix::{ChannelPrefix, DEFAULT_CHANNEL_PREFIX, InvalidChannelPrefix};
pub use live_channel::RedisLiveChannel;
pub use url::{InvalidRedisUrl, RedisUrl};

use channel_map::{ChannelMap, ChannelSender};
use wire_message::{LiveWireMessage, WireMessage};

/// Default local buffer capacity per subscribed channel.
pub const DEFAULT_CHANNEL_CAPACITY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

fn default_channel_capacity() -> NonZeroUsize {
    DEFAULT_CHANNEL_CAPACITY
}

/// Configuration for [`RedisEventBus`] and [`RedisLiveObjectBus`].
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

enum PendingSubscribe {
    Event {
        receiver: broadcast::Receiver<EventBusMessage>,
        reply: oneshot::Sender<Result<RedisStream<EventBusMessage>, anyhow::Error>>,
    },
    Live {
        receiver: broadcast::Receiver<LiveObjectBusMessage>,
        ignore_lagged: bool,
        reply: oneshot::Sender<Result<RedisStream<LiveObjectBusMessage>, anyhow::Error>>,
    },
}

impl PendingSubscribe {
    fn reply_ok(self, channel: String, commands: mpsc::UnboundedSender<Command>) {
        match self {
            Self::Event { receiver, reply } => {
                let stream = RedisStream::new(receiver, commands, channel, false);

                let _ = reply.send(Ok(stream));
            }
            Self::Live {
                receiver,
                ignore_lagged,
                reply,
            } => {
                let stream = RedisStream::new(receiver, commands, channel, ignore_lagged);

                let _ = reply.send(Ok(stream));
            }
        }
    }

    fn reply_err(self, error: anyhow::Error) {
        match self {
            Self::Event { reply, .. } => {
                let _ = reply.send(Err(error));
            }
            Self::Live { reply, .. } => {
                let _ = reply.send(Err(error));
            }
        }
    }
}

enum SubscribeKind {
    Event {
        reply: oneshot::Sender<Result<RedisStream<EventBusMessage>, anyhow::Error>>,
    },
    Live {
        ignore_lagged: bool,
        reply: oneshot::Sender<Result<RedisStream<LiveObjectBusMessage>, anyhow::Error>>,
    },
}

impl SubscribeKind {
    fn create_channel(self, capacity: NonZeroUsize) -> (ChannelSender, PendingSubscribe) {
        match self {
            Self::Event { reply } => {
                let (sender, receiver) = broadcast::channel(capacity.get());

                (
                    ChannelSender::Event(sender),
                    PendingSubscribe::Event { receiver, reply },
                )
            }
            Self::Live {
                ignore_lagged,
                reply,
            } => {
                let (sender, receiver) = broadcast::channel(capacity.get());

                (
                    ChannelSender::Live(sender),
                    PendingSubscribe::Live {
                        receiver,
                        ignore_lagged,
                        reply,
                    },
                )
            }
        }
    }

    fn reply_existing(
        self,
        sender: &ChannelSender,
        channel: String,
        commands: mpsc::UnboundedSender<Command>,
    ) {
        match (self, sender) {
            (Self::Event { reply }, ChannelSender::Event(tx)) => {
                let stream = RedisStream::new(tx.subscribe(), commands, channel, false);

                let _ = reply.send(Ok(stream));
            }
            (
                Self::Live {
                    ignore_lagged,
                    reply,
                },
                ChannelSender::Live(tx),
            ) => {
                let stream = RedisStream::new(tx.subscribe(), commands, channel, ignore_lagged);

                let _ = reply.send(Ok(stream));
            }
            (Self::Event { reply }, _) => {
                let _ = reply.send(Err(anyhow::anyhow!("redis channel kind mismatch")));
            }
            (Self::Live { reply, .. }, _) => {
                let _ = reply.send(Err(anyhow::anyhow!("redis channel kind mismatch")));
            }
        }
    }
}

enum Command {
    Subscribe {
        channel: String,
        commands: mpsc::UnboundedSender<Command>,
        kind: SubscribeKind,
    },
    Unsubscribe {
        channel: String,
    },
}

#[cfg_attr(test, mockall::automock)]
#[async_trait]
trait SubscriptionTransport: Send + Sync {
    async fn subscribe(&mut self, channel: &str) -> Result<(), anyhow::Error>;

    async fn unsubscribe(&mut self, channel: &str) -> Result<(), anyhow::Error>;
}

#[async_trait]
impl SubscriptionTransport for ConnectionManager {
    async fn subscribe(&mut self, channel: &str) -> Result<(), anyhow::Error> {
        ConnectionManager::subscribe(self, channel)
            .await
            .map_err(Into::into)
    }

    async fn unsubscribe(&mut self, channel: &str) -> Result<(), anyhow::Error> {
        ConnectionManager::unsubscribe(self, channel)
            .await
            .map_err(Into::into)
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
            Command::Subscribe {
                channel,
                commands,
                kind,
            } => {
                let (pending, gen_before) = {
                    let mut state = channels.lock();

                    if let Some(sender) = state.channels.get(&channel) {
                        kind.reply_existing(sender, channel, commands);

                        continue;
                    }

                    let (sender, pending) = kind.create_channel(channel_capacity);
                    let generation = state.generation;

                    state.channels.insert(channel.clone(), sender);

                    (pending, generation)
                };

                match connection.subscribe(&channel).await {
                    Ok(()) => {
                        let disconnected = {
                            let state = channels.lock();

                            state.generation != gen_before || !state.channels.contains_key(&channel)
                        };

                        if disconnected {
                            if let Err(error) = connection.unsubscribe(&channel).await {
                                tracing::warn!(
                                    %error,
                                    "redis pub/sub cleanup unsubscribe failed"
                                );
                            }

                            pending
                                .reply_err(anyhow::anyhow!("redis disconnected during subscribe"));

                            continue;
                        }

                        pending.reply_ok(channel, commands);
                    }

                    Err(error) => {
                        channels.lock().channels.remove(&channel);

                        pending.reply_err(error);
                    }
                }
            }

            Command::Unsubscribe { channel } => {
                let removed = match channels.lock().channels.entry(channel) {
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

async fn connect_connection(
    url: &RedisUrl,
    channel_capacity: NonZeroUsize,
) -> Result<(ConnectionManager, mpsc::UnboundedSender<Command>), anyhow::Error> {
    let client = Client::open(url.to_resp3_connection_info())?;

    let channels = Arc::new(ChannelMap::default());
    let push_channels = Arc::clone(&channels);

    let manager_config = ConnectionManagerConfig::new().set_push_sender(move |push| {
        let _guard =
            tracing::info_span!(parent: None, "redis_event_bus", subsystem = "redis_event_bus")
                .entered();

        push_channels.handle_push(push);

        Ok::<(), ()>(())
    });

    let connection = client
        .get_connection_manager_with_config(manager_config)
        .await?;

    let (commands, command_rx) = mpsc::unbounded_channel();

    tokio::spawn(
        run_subscription_loop(connection.clone(), channels, channel_capacity, command_rx)
            .instrument(tracing::info_span!(
                parent: None,
                "redis_event_bus",
                subsystem = "redis_event_bus",
            )),
    );

    Ok((connection, commands))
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
        let (connection, commands) =
            connect_connection(&config.url, config.channel_capacity).await?;

        Ok(Self {
            connection,
            commands,
            channel_prefix: config.channel_prefix,
        })
    }

    /// Creates a [`RedisLiveObjectBus`] sharing this bus's Redis connection, prefix, and capacity.
    pub fn live_object_bus(&self) -> RedisLiveObjectBus {
        RedisLiveObjectBus {
            connection: self.connection.clone(),
            commands: self.commands.clone(),
            channel_prefix: self.channel_prefix.clone(),
        }
    }

    /// Returns a clone of the underlying multiplexed [`ConnectionManager`].
    pub fn connection(&self) -> ConnectionManager {
        self.connection.clone()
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
        let payload = Vec::try_from(WireMessage::from(message)).map_err(anyhow::Error::from)?;

        let _: usize = self
            .connection
            .clone()
            .publish(channel.as_str(), payload)
            .await
            .map_err(anyhow::Error::from)?;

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
                channel: channel.into(),
                commands: self.commands.clone(),
                kind: SubscribeKind::Event { reply: reply_tx },
            })
            .map_err(|_| anyhow::anyhow!("redis subscription worker stopped"))?;

        let stream = reply_rx
            .await
            .map_err(|_| anyhow::anyhow!("redis subscription worker stopped"))??;

        Ok(Box::pin(stream))
    }
}

/// Redis RESP3 Pub/Sub [`LiveObjectBus`] backed by a multiplexed [`ConnectionManager`].
#[derive(Clone)]
pub struct RedisLiveObjectBus {
    connection: ConnectionManager,
    commands: mpsc::UnboundedSender<Command>,
    channel_prefix: ChannelPrefix,
}

impl RedisLiveObjectBus {
    /// Connects to Redis over RESP3 and initializes a standalone LiveObject bus.
    pub async fn connect(config: RedisEventBusConfig) -> Result<Self, LiveObjectBusError> {
        let (connection, commands) =
            connect_connection(&config.url, config.channel_capacity).await?;

        Ok(Self {
            connection,
            commands,
            channel_prefix: config.channel_prefix,
        })
    }
}

#[async_trait]
impl LiveObjectBus for RedisLiveObjectBus {
    async fn publish(
        &self,
        tenant_id: TenantId,
        channel: LiveObjectChannel,
        message: LiveObjectBusMessage,
    ) -> Result<(), LiveObjectBusError> {
        let name = RedisLiveChannel::new(&self.channel_prefix, tenant_id, channel);
        let payload = Vec::try_from(LiveWireMessage::from(message))?;

        let _: usize = self
            .connection
            .clone()
            .publish(name.as_str(), payload)
            .await
            .map_err(anyhow::Error::from)?;

        Ok(())
    }

    async fn subscribe(
        &self,
        tenant_id: TenantId,
        channel: LiveObjectChannel,
    ) -> Result<LiveObjectStream, LiveObjectBusError> {
        let name = RedisLiveChannel::new(&self.channel_prefix, tenant_id, channel);
        let ignore_lagged = matches!(channel, LiveObjectChannel::Presence(_));
        let (reply_tx, reply_rx) = oneshot::channel();

        self.commands
            .send(Command::Subscribe {
                channel: name.into(),
                commands: self.commands.clone(),
                kind: SubscribeKind::Live {
                    ignore_lagged,
                    reply: reply_tx,
                },
            })
            .map_err(|_| anyhow::anyhow!("redis subscription worker stopped"))?;

        let stream = reply_rx
            .await
            .map_err(|_| anyhow::anyhow!("redis subscription worker stopped"))??;

        Ok(Box::pin(stream))
    }
}

struct RedisStream<M> {
    stream: Option<BroadcastStream<M>>,
    commands: mpsc::UnboundedSender<Command>,
    channel: String,
    ignore_lagged: bool,
}

impl<M: Clone + Send + 'static> RedisStream<M> {
    fn new(
        receiver: broadcast::Receiver<M>,
        commands: mpsc::UnboundedSender<Command>,
        channel: String,
        ignore_lagged: bool,
    ) -> Self {
        Self {
            stream: Some(BroadcastStream::new(receiver)),
            commands,
            channel,
            ignore_lagged,
        }
    }
}

impl<M: Clone + Send + 'static> Stream for RedisStream<M> {
    type Item = Result<M, EventStreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            let Some(stream) = self.stream.as_mut() else {
                return Poll::Ready(None);
            };

            match Pin::new(stream).poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(Ok(message))) => return Poll::Ready(Some(Ok(message))),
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

impl<M> Drop for RedisStream<M> {
    fn drop(&mut self) {
        self.stream.take();

        let _ = self.commands.send(Command::Unsubscribe {
            channel: std::mem::take(&mut self.channel),
        });
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::PluginInstanceId;
    use futures::StreamExt;
    use mockall::predicate::eq;
    use redis::{PushInfo, PushKind};
    use tokio::sync::Notify;
    use uuid::Uuid;

    use crate::LiveObjectControlEvent;

    use super::*;

    fn sample_channel(id: u128) -> String {
        let tenant = TenantId::from(Uuid::from_u128(1));

        let source = EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(id)),
        };

        RedisBusChannel::new(&ChannelPrefix::default(), tenant, source).into()
    }

    async fn subscribe_event_channel(
        commands: &mpsc::UnboundedSender<Command>,
        channel: &str,
    ) -> Result<RedisStream<EventBusMessage>, anyhow::Error> {
        let (reply_tx, reply_rx) = oneshot::channel();

        commands
            .send(Command::Subscribe {
                channel: channel.to_owned(),
                commands: commands.clone(),
                kind: SubscribeKind::Event { reply: reply_tx },
            })
            .unwrap();

        reply_rx.await.unwrap()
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
            Arc::clone(&channels),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let first = subscribe_event_channel(&commands, &channel).await.unwrap();
        let second = subscribe_event_channel(&commands, &channel).await.unwrap();

        assert_eq!(channels.len(), 1);

        drop(first);

        // Confirm `first`'s queued unsubscribe was processed without removing the channel.
        let third = subscribe_event_channel(&commands, &channel).await.unwrap();

        assert_eq!(channels.len(), 1);

        drop(second);
        drop(third);
        drop(commands);

        worker.await.unwrap();

        assert!(channels.is_empty());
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
            Arc::clone(&channels),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let first = subscribe_event_channel(&commands, &channel).await.unwrap();

        // Queue a resubscribe ahead of `first`'s drop-triggered unsubscribe.
        let (reply_tx, reply_rx) = oneshot::channel();

        commands
            .send(Command::Subscribe {
                channel: channel.clone(),
                commands: commands.clone(),
                kind: SubscribeKind::Event { reply: reply_tx },
            })
            .unwrap();

        drop(first);

        let second = reply_rx.await.unwrap().unwrap();

        assert_eq!(channels.len(), 1);

        drop(second);
        drop(commands);

        worker.await.unwrap();

        assert!(channels.is_empty());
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
            .returning(|_| Err(anyhow::anyhow!("redis down")));

        let (commands, command_rx) = mpsc::unbounded_channel();

        let worker = tokio::spawn(run_subscription_loop(
            transport,
            Arc::clone(&channels),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        assert!(subscribe_event_channel(&commands, &channel).await.is_err());
        assert!(channels.is_empty());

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
            .returning(|_| Err(anyhow::anyhow!("timeout")));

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
            Arc::clone(&channels),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let stream_a = subscribe_event_channel(&commands, &channel_a)
            .await
            .unwrap();

        drop(stream_a);

        let stream_b = subscribe_event_channel(&commands, &channel_b)
            .await
            .unwrap();

        assert_eq!(channels.len(), 1);

        drop(stream_b);
        drop(commands);

        worker.await.unwrap();

        assert!(channels.is_empty());
    }

    #[tokio::test]
    async fn unsubscribes_immediately_when_subscribe_caller_cancels_before_reply() {
        let channel = sample_channel(20);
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
            Arc::clone(&channels),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let (reply_tx, reply_rx) = oneshot::channel();
        drop(reply_rx);

        commands
            .send(Command::Subscribe {
                channel,
                commands: commands.clone(),
                kind: SubscribeKind::Event { reply: reply_tx },
            })
            .unwrap();

        drop(commands);

        worker.await.unwrap();

        assert!(channels.is_empty());
    }

    #[tokio::test]
    async fn unsubscribes_when_subscribe_caller_cancels_after_reply_is_sent() {
        let slow_channel = sample_channel(21);
        let fast_channel = sample_channel(22);
        let slow_barrier_channel = sample_channel(23);
        let fast_barrier_channel = sample_channel(24);
        let channels = Arc::new(ChannelMap::default());
        let slow_subscribed = Arc::new(Notify::new());
        let slow_subscribed_clone = Arc::clone(&slow_subscribed);
        let mut transport = MockSubscriptionTransport::new();

        transport
            .expect_subscribe()
            .with(eq(slow_channel.clone()))
            .once()
            .returning(move |_| {
                slow_subscribed_clone.notify_one();

                Ok(())
            });

        transport
            .expect_unsubscribe()
            .with(eq(slow_channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_subscribe()
            .with(eq(fast_channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_unsubscribe()
            .with(eq(fast_channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_subscribe()
            .with(eq(slow_barrier_channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_unsubscribe()
            .with(eq(slow_barrier_channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_subscribe()
            .with(eq(fast_barrier_channel.clone()))
            .once()
            .returning(|_| Ok(()));

        transport
            .expect_unsubscribe()
            .with(eq(fast_barrier_channel.clone()))
            .once()
            .returning(|_| Ok(()));

        let (commands, command_rx) = mpsc::unbounded_channel();

        let worker = tokio::spawn(run_subscription_loop(
            transport,
            Arc::clone(&channels),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        // Slow path: worker sends `Ok(stream)` into `slow_reply_rx`, then caller drops `slow_reply_rx` unread.
        let (slow_reply_tx, slow_reply_rx) = oneshot::channel();

        commands
            .send(Command::Subscribe {
                channel: slow_channel,
                commands: commands.clone(),
                kind: SubscribeKind::Event {
                    reply: slow_reply_tx,
                },
            })
            .unwrap();

        slow_subscribed.notified().await;

        let slow_barrier = subscribe_event_channel(&commands, &slow_barrier_channel)
            .await
            .unwrap();

        drop(slow_reply_rx);
        drop(slow_barrier);

        // Fast path: subscriber A drops while subscriber B's stream sits unread inside `fast_reply_rx`.
        let first = subscribe_event_channel(&commands, &fast_channel)
            .await
            .unwrap();

        let (fast_reply_tx, fast_reply_rx) = oneshot::channel();

        commands
            .send(Command::Subscribe {
                channel: fast_channel,
                commands: commands.clone(),
                kind: SubscribeKind::Event {
                    reply: fast_reply_tx,
                },
            })
            .unwrap();

        drop(first);

        let fast_barrier = subscribe_event_channel(&commands, &fast_barrier_channel)
            .await
            .unwrap();

        drop(fast_reply_rx);
        drop(fast_barrier);
        drop(commands);

        worker.await.unwrap();

        assert!(channels.is_empty());
    }

    #[tokio::test]
    async fn disconnect_during_inflight_subscribe_unsubscribes_and_returns_error() {
        let channel = sample_channel(30);
        let channels = Arc::new(ChannelMap::default());
        let disconnect_channels = Arc::clone(&channels);
        let mut transport = MockSubscriptionTransport::new();

        transport
            .expect_subscribe()
            .with(eq(channel.clone()))
            .once()
            .returning(move |_| {
                disconnect_channels.handle_push(PushInfo {
                    kind: PushKind::Disconnection,
                    data: vec![],
                });

                Ok(())
            });

        transport
            .expect_unsubscribe()
            .with(eq(channel.clone()))
            .once()
            .returning(|_| Ok(()));

        let (commands, command_rx) = mpsc::unbounded_channel();

        let worker = tokio::spawn(run_subscription_loop(
            transport,
            Arc::clone(&channels),
            DEFAULT_CHANNEL_CAPACITY,
            command_rx,
        ));

        let result = subscribe_event_channel(&commands, &channel).await;

        assert!(result.is_err());
        assert!(channels.is_empty());

        drop(commands);

        worker.await.unwrap();
    }

    #[tokio::test]
    async fn redis_stream_respects_ignore_lagged_setting() {
        let (commands, _command_rx) = mpsc::unbounded_channel();
        let (tx, rx_ignore) = broadcast::channel(2);
        let rx_error = tx.subscribe();

        let mut ignoring = RedisStream::new(rx_ignore, commands.clone(), sample_channel(10), true);
        let mut strict = RedisStream::new(rx_error, commands, sample_channel(10), false);

        for seq in 0..5u64 {
            tx.send(LiveObjectBusMessage::Control(
                LiveObjectControlEvent::Compacted {
                    snapshot_seq: seq,
                    byte_size: seq,
                },
            ))
            .unwrap();
        }

        assert_eq!(
            ignoring.next().await.unwrap().unwrap(),
            LiveObjectBusMessage::Control(LiveObjectControlEvent::Compacted {
                snapshot_seq: 3,
                byte_size: 3,
            })
        );

        assert!(matches!(
            strict.next().await,
            Some(Err(EventStreamError::TransportFailure(_)))
        ));
    }
}
