//! Tenant- and source-scoped pub/sub bus traits and adapters for plugin events and LiveObjects.

use std::pin::Pin;

use async_trait::async_trait;
use canopy_protocol::{LiveObjectId, TenantId, UserId};
pub use canopy_protocol::{
    PluginPolicy,
    events::{Event, EventSource},
};
use futures::stream::Stream;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(feature = "in-memory")]
pub mod in_memory;

#[cfg(feature = "in-memory")]
pub use in_memory::{InMemoryEventBusConfig, LocalEventBus, LocalLiveObjectBus};

#[cfg(feature = "redis")]
pub mod redis;

#[cfg(feature = "redis")]
pub use redis::{
    ChannelPrefix, InvalidChannelPrefix, InvalidRedisUrl, RedisBusChannel, RedisEventBus,
    RedisEventBusConfig, RedisLiveChannel, RedisLiveObjectBus, RedisUrl,
};

/// Configuration selecting an [`EventBus`] and [`LiveObjectBus`] backend.
#[cfg(any(feature = "in-memory", feature = "redis"))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case")]
pub enum EventBusConfig {
    #[cfg(feature = "in-memory")]
    Local(InMemoryEventBusConfig),
    #[cfg(feature = "redis")]
    Redis(RedisEventBusConfig),
}

#[cfg(feature = "in-memory")]
impl Default for EventBusConfig {
    fn default() -> Self {
        Self::Local(InMemoryEventBusConfig::default())
    }
}

/// An event bus message pairing an [`Event`] with its server-side access policy.
#[derive(Clone, Debug, PartialEq)]
pub struct EventBusMessage {
    pub event: Event,
    pub access: PluginPolicy,
}

/// Error reported by an active [`EventStream`] or [`LiveObjectStream`].
#[derive(Debug, thiserror::Error)]
pub enum EventStreamError {
    #[error("event bus transport failure: {0}")]
    TransportFailure(#[source] anyhow::Error),
}

#[cfg(any(feature = "in-memory", feature = "redis"))]
impl From<tokio_stream::wrappers::errors::BroadcastStreamRecvError> for EventStreamError {
    fn from(value: tokio_stream::wrappers::errors::BroadcastStreamRecvError) -> Self {
        Self::TransportFailure(value.into())
    }
}

/// Event stream of a subscription.
pub type EventStream =
    Pin<Box<dyn Stream<Item = Result<EventBusMessage, EventStreamError>> + Send>>;

/// Error returned by [`EventBus`] operations.
#[derive(Debug, thiserror::Error)]
pub enum EventBusError {
    #[error("event bus operation failed: {0}")]
    InternalError(#[from] anyhow::Error),
}

/// Publishes events and exposes source-scoped streams to subscribers.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait EventBus: Send + Sync {
    /// Publishes an event to every subscriber of its tenant and source.
    async fn publish(
        &self,
        tenant_id: TenantId,
        message: EventBusMessage,
    ) -> Result<(), EventBusError>;

    /// Subscribes to events for a tenant and source.
    async fn subscribe(
        &self,
        tenant_id: TenantId,
        source: EventSource,
    ) -> Result<EventStream, EventBusError>;
}

/// Pub/sub channel topic for a LiveObject.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LiveObjectChannel {
    Ops(LiveObjectId),
    Presence(LiveObjectId),
    Control(LiveObjectId),
}

/// Control invalidation event broadcast across server nodes for a LiveObject.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveObjectControlEvent {
    AccessChanged,
    Deleted,
    Compacted { snapshot_seq: u64, byte_size: u64 },
}

/// Message published over [`LiveObjectBus`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveObjectBusMessage {
    Update {
        origin_node_id: Uuid,
        origin_conn_id: u64,
        seq: u64,
        author_id: UserId,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
    Presence {
        origin_node_id: Uuid,
        origin_conn_id: u64,
        user_id: UserId,
        client_id: u64,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
    Control(LiveObjectControlEvent),
}

/// LiveObject pub/sub stream of a subscription.
pub type LiveObjectStream =
    Pin<Box<dyn Stream<Item = Result<LiveObjectBusMessage, EventStreamError>> + Send>>;

/// Error returned by [`LiveObjectBus`] operations.
#[derive(Debug, thiserror::Error)]
pub enum LiveObjectBusError {
    #[error("live object bus operation failed: {0}")]
    InternalError(#[from] anyhow::Error),
}

/// Publishes LiveObject deltas, ephemeral presence, and control invalidations across nodes.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait LiveObjectBus: Send + Sync {
    /// Publishes a message to every subscriber of the given tenant and LiveObject channel.
    async fn publish(
        &self,
        tenant_id: TenantId,
        channel: LiveObjectChannel,
        message: LiveObjectBusMessage,
    ) -> Result<(), LiveObjectBusError>;

    /// Subscribes to messages for a tenant and LiveObject channel.
    async fn subscribe(
        &self,
        tenant_id: TenantId,
        channel: LiveObjectChannel,
    ) -> Result<LiveObjectStream, LiveObjectBusError>;
}
