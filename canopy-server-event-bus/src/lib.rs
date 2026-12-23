//! Tenant- and source-scoped event bus trait and adapters.

use std::pin::Pin;

use async_trait::async_trait;
use canopy_protocol::TenantId;
pub use canopy_protocol::{
    PluginPolicy,
    events::{Event, EventSource},
};
use futures::stream::Stream;

#[cfg(feature = "in-memory")]
pub mod in_memory;

#[cfg(feature = "in-memory")]
pub use in_memory::{InMemoryEventBusConfig, LocalEventBus};

#[cfg(feature = "redis")]
pub mod redis;

#[cfg(feature = "redis")]
pub use redis::{
    ChannelPrefix, InvalidChannelPrefix, InvalidRedisUrl, RedisBusChannel, RedisEventBus,
    RedisEventBusConfig, RedisUrl,
};

/// Configuration selecting an [`EventBus`] backend.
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

/// Error reported by an active [`EventStream`].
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

#[derive(Debug, thiserror::Error)]
pub enum EventBusError {
    #[error("event bus operation failed")]
    InternalError(anyhow::Error),
}

/// Publishes events and exposes source-scoped streams to subscribers.
#[cfg_attr(feature = "mock", mockall::automock)]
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
