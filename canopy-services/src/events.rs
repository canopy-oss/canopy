//! Event stream service and transport trait.

use std::{collections::HashMap, future::poll_fn, sync::Arc, task::Poll};

use async_trait::async_trait;
use canopy_protocol::{PluginInstanceId, PluginPolicy};

pub use canopy_protocol::events::{ClientMessage, Event, EventSource, ServerMessage};
pub use canopy_server_event_bus::{
    EventBus, EventBusError, EventBusMessage, EventStream, EventStreamError,
};

use crate::{
    authn::AuthenticatedPrincipal,
    authz::{AccessRequirement, AuthorizationError, AuthorizationService},
};

#[cfg(test)]
mod tests;

/// Maximum concurrent subscriptions allowed per connection.
const DEFAULT_MAX_SUBSCRIPTIONS: usize = 64;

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

    async fn next(&mut self) -> Option<Result<EventBusMessage, EventStreamError>> {
        poll_fn(|cx| {
            for stream in self.streams.values_mut() {
                if let Poll::Ready(item) = stream.as_mut().poll_next(cx) {
                    return Poll::Ready(item);
                }
            }

            Poll::Pending
        })
        .await
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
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
    authorization: Arc<AuthorizationService>,
    bus: Arc<dyn EventBus>,
    config: EventServiceConfig,
}

impl EventService {
    pub fn new(
        authorization: Arc<AuthorizationService>,
        bus: Arc<dyn EventBus>,
        config: EventServiceConfig,
    ) -> Self {
        Self {
            authorization,
            bus,
            config,
        }
    }

    /// Serves an event session over `transport` until the peer disconnects or an error occurs.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn serve<T: Transport>(&self, principal: &AuthenticatedPrincipal, mut transport: T) {
        let tenant_id = principal.tenant_id;

        let mut subscriptions = SubscriptionSet::new();

        loop {
            tokio::select! {
                event = subscriptions.next() => match event {
                    Some(Ok(published)) => {
                        let EventSource::PluginInstance { instance_id } = published.event.source;

                        if !self.visible(principal, instance_id).await {
                            subscriptions.remove(&instance_id);

                            if transport
                                .send(ServerMessage::Unsubscribed { instance_id })
                                .await
                                .is_err()
                            {
                                return;
                            }

                            continue;
                        }

                        if !self.allowed(principal, &published.access).await {
                            continue;
                        }

                        if transport
                            .send(ServerMessage::Event(published.event))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }

                    Some(Err(error)) => {
                        tracing::warn!(tenant_id = %tenant_id, %error, "closing event session after bus error");

                        transport.close().await;

                        return;
                    }

                    None => {
                        tracing::warn!(tenant_id = %tenant_id, "closing event session because the event bus disconnected");

                        transport.close().await;

                        return;
                    }
                },

                received = transport.recv() => match received {
                    Some(Ok(command)) => match self
                        .handle_command(principal, &mut subscriptions, command)
                        .await
                    {
                        Ok(response) => {
                            if transport.send(response).await.is_err() {
                                return;
                            }
                        }

                        Err(error) => {
                            tracing::warn!(
                                tenant_id = %tenant_id,
                                %error,
                                "closing event session after bus subscription error"
                            );

                            transport.close().await;

                            return;
                        }
                    },

                    Some(Err(_)) | None => return,
                }
            }
        }
    }

    async fn visible(&self, principal: &AuthenticatedPrincipal, id: PluginInstanceId) -> bool {
        match self
            .authorization
            .authorize(principal, &AccessRequirement::PluginInstance(id))
            .await
        {
            Ok(()) => true,
            Err(AuthorizationError::Forbidden | AuthorizationError::InsufficientScope(_)) => false,
            Err(AuthorizationError::Internal(error)) => {
                tracing::warn!(tenant = %principal.tenant_id, %id, %error, "event access check failed");

                false
            }
        }
    }

    async fn allowed(&self, principal: &AuthenticatedPrincipal, policy: &PluginPolicy) -> bool {
        match self
            .authorization
            .authorize(principal, &AccessRequirement::Policy(policy.clone()))
            .await
        {
            Ok(()) => true,
            Err(AuthorizationError::Forbidden | AuthorizationError::InsufficientScope(_)) => false,
            Err(AuthorizationError::Internal(error)) => {
                tracing::warn!(tenant = %principal.tenant_id, %error, "event policy check failed");

                false
            }
        }
    }

    async fn handle_command(
        &self,
        principal: &AuthenticatedPrincipal,
        subscriptions: &mut SubscriptionSet,
        command: ClientMessage,
    ) -> Result<ServerMessage, EventBusError> {
        match command {
            ClientMessage::Subscribe { instance_id } => {
                if !self.visible(principal, instance_id).await {
                    subscriptions.remove(&instance_id);

                    return Ok(ServerMessage::Error {
                        message: "subscription failed".into(),
                    });
                }

                if subscriptions.contains(&instance_id) {
                    return Ok(ServerMessage::Subscribed { instance_id });
                }

                if subscriptions.len() >= self.config.max_subscriptions {
                    return Ok(ServerMessage::Error {
                        message: "subscription limit reached".into(),
                    });
                }

                let source = EventSource::PluginInstance { instance_id };

                let stream = self.bus.subscribe(principal.tenant_id, source).await?;

                subscriptions.insert(instance_id, stream);

                Ok(ServerMessage::Subscribed { instance_id })
            }

            ClientMessage::Unsubscribe { instance_id } => {
                subscriptions.remove(&instance_id);

                Ok(ServerMessage::Unsubscribed { instance_id })
            }
        }
    }
}
