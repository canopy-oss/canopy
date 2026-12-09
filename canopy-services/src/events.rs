//! Event stream service and transport trait.

use std::{collections::HashMap, future::poll_fn, sync::Arc, task::Poll};

use async_trait::async_trait;
use canopy_server_repositories::{plugin_instance::PluginInstanceId, tenant::TenantId};
use serde::{Deserialize, Serialize};

pub use canopy_server_event_bus::{
    Event, EventBus, EventBusError, EventSource, EventStream, EventStreamError,
};

#[cfg(test)]
mod tests;

/// Maximum concurrent subscriptions allowed per connection.
const DEFAULT_MAX_SUBSCRIPTIONS: usize = 64;

/// Inbound client command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Subscribe { instance_id: PluginInstanceId },
    Unsubscribe { instance_id: PluginInstanceId },
}

/// Outbound server message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Subscribed { instance_id: PluginInstanceId },
    Unsubscribed { instance_id: PluginInstanceId },
    Event(Event),
    Error { message: String },
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("transport closed")]
    Closed,
    #[error("transport failure: {0}")]
    Io(#[source] anyhow::Error),
}

/// Bidirectional typed message transport.
#[async_trait]
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait Transport: Send {
    async fn send(&mut self, message: ServerMessage) -> Result<(), TransportError>;

    async fn recv(&mut self) -> Option<Result<ClientMessage, TransportError>>;

    async fn close(&mut self) {}
}

struct SubscriptionSet {
    streams: HashMap<PluginInstanceId, EventStream>,
}

impl SubscriptionSet {
    fn new() -> Self {
        Self {
            streams: HashMap::new(),
        }
    }

    fn len(&self) -> usize {
        self.streams.len()
    }

    fn contains(&self, instance_id: &PluginInstanceId) -> bool {
        self.streams.contains_key(instance_id)
    }

    fn insert(&mut self, instance_id: PluginInstanceId, stream: EventStream) {
        self.streams.insert(instance_id, stream);
    }

    fn remove(&mut self, instance_id: &PluginInstanceId) {
        self.streams.remove(instance_id);
    }

    async fn next(&mut self) -> Result<Event, EventStreamError> {
        poll_fn(|cx| {
            let mut closed = Vec::new();

            for (&instance_id, stream) in &mut self.streams {
                match stream.as_mut().poll_next(cx) {
                    Poll::Ready(Some(item)) => return Poll::Ready(item),
                    Poll::Ready(None) => closed.push(instance_id),
                    Poll::Pending => {}
                }
            }

            for instance_id in closed {
                self.streams.remove(&instance_id);
            }

            Poll::Pending
        })
        .await
    }
}

#[derive(Debug, Clone)]
pub struct EventServiceConfig {
    pub max_subscriptions: usize,
}

impl Default for EventServiceConfig {
    fn default() -> Self {
        Self {
            max_subscriptions: DEFAULT_MAX_SUBSCRIPTIONS,
        }
    }
}

pub struct EventService {
    bus: Arc<dyn EventBus>,
    config: EventServiceConfig,
}

impl EventService {
    pub fn new(bus: Arc<dyn EventBus>, config: EventServiceConfig) -> Self {
        Self { bus, config }
    }

    /// Serves an event session over `transport` until the peer disconnects or an error occurs.
    pub async fn serve<T: Transport>(&self, tenant_id: TenantId, mut transport: T) {
        let mut subscriptions = SubscriptionSet::new();

        loop {
            tokio::select! {
                event = subscriptions.next() => match event {
                    Ok(event) => {
                        if transport.send(ServerMessage::Event(event)).await.is_err() {
                            return;
                        }
                    }

                    Err(error) => {
                        tracing::warn!(tenant_id = %tenant_id, %error, "closing event session after bus error");

                        transport.close().await;

                        return;
                    }
                },

                received = transport.recv() => match received {
                    Some(Ok(command)) => {
                        let response = self
                            .handle_command(tenant_id, &mut subscriptions, command)
                            .await;

                        if transport.send(response).await.is_err() {
                            return;
                        }
                    }

                    Some(Err(_)) | None => return,
                }
            }
        }
    }

    async fn handle_command(
        &self,
        tenant_id: TenantId,
        subscriptions: &mut SubscriptionSet,
        command: ClientMessage,
    ) -> ServerMessage {
        match command {
            ClientMessage::Subscribe { instance_id } => {
                if subscriptions.contains(&instance_id) {
                    return ServerMessage::Subscribed { instance_id };
                }

                if subscriptions.len() >= self.config.max_subscriptions {
                    return ServerMessage::Error {
                        message: "subscription limit reached".into(),
                    };
                }

                let source = EventSource::PluginInstance { instance_id };

                match self.bus.subscribe(tenant_id, source).await {
                    Ok(stream) => {
                        subscriptions.insert(instance_id, stream);

                        ServerMessage::Subscribed { instance_id }
                    }

                    Err(error) => {
                        tracing::warn!(tenant_id = %tenant_id, %instance_id, %error, "event subscription failed");

                        ServerMessage::Error {
                            message: "subscription failed".into(),
                        }
                    }
                }
            }

            ClientMessage::Unsubscribe { instance_id } => {
                subscriptions.remove(&instance_id);

                ServerMessage::Unsubscribed { instance_id }
            }
        }
    }
}
