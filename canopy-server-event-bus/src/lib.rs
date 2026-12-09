//! Tenant- and source-scoped event bus trait and adapters.

use std::pin::Pin;

use async_trait::async_trait;
use canopy_server_repositories::{plugin_instance::PluginInstanceId, tenant::TenantId};
use futures::stream::Stream;
use serde::{Deserialize, Serialize};

#[cfg(feature = "in-memory")]
pub mod in_memory;

#[cfg(feature = "in-memory")]
pub use in_memory::{InMemoryEventBusConfig, LocalEventBus};

/// Origin of a published event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventSource {
    PluginInstance { instance_id: PluginInstanceId },
}

/// An event published to subscribers of its tenant and source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub name: String,
    pub source: EventSource,
    pub payload: serde_json::Value,
}

/// Error reported by an active [`EventStream`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EventStreamError {
    #[error("subscriber lagged by {0} events")]
    Lagged(u64),
}

/// Event stream of a subscription.
pub type EventStream = Pin<Box<dyn Stream<Item = Result<Event, EventStreamError>> + Send>>;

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
    async fn publish(&self, tenant_id: TenantId, event: Event) -> Result<(), EventBusError>;

    /// Subscribes to events for a tenant and source.
    async fn subscribe(
        &self,
        tenant_id: TenantId,
        source: EventSource,
    ) -> Result<EventStream, EventBusError>;
}
