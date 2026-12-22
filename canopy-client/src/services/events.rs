use std::pin::Pin;

use async_trait::async_trait;
use canopy_protocol::{
    PluginInstanceId,
    events::{ClientMessage, Event, ServerMessage},
};
use futures::{Sink, Stream, channel::mpsc};
use serde::{Deserialize, Serialize};

mod bridge;
mod bus;
pub(crate) mod websocket;

pub(crate) use bridge::PluginHostBridge;
pub(crate) use bus::EventBusError;

/// Connection state of the host event bus link for a plugin instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostLinkState {
    Connected,
    Disconnected,
}

/// Event delivered from the host event bus to a subscribed plugin instance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostBusEvent {
    HostLinkStateChange { state: HostLinkState },
    PluginEvent { event: Event },
}

/// Transport or serialization error on the event stream.
#[derive(Debug, thiserror::Error)]
pub enum EventStreamError {
    #[error(transparent)]
    Transport(#[from] anyhow::Error),
}

/// Bidirectional stream of server/client event bus messages.
#[cfg(not(target_arch = "wasm32"))]
pub trait EventStream:
    Stream<Item = Result<ServerMessage, EventStreamError>>
    + Sink<ClientMessage, Error = EventStreamError>
    + Send
    + Unpin
{
}

#[cfg(not(target_arch = "wasm32"))]
impl<T> EventStream for T where
    T: Stream<Item = Result<ServerMessage, EventStreamError>>
        + Sink<ClientMessage, Error = EventStreamError>
        + Send
        + Unpin
{
}

/// Bidirectional stream of server/client event bus messages.
#[cfg(target_arch = "wasm32")]
pub trait EventStream:
    Stream<Item = Result<ServerMessage, EventStreamError>>
    + Sink<ClientMessage, Error = EventStreamError>
    + Unpin
{
}

#[cfg(target_arch = "wasm32")]
impl<T> EventStream for T where
    T: Stream<Item = Result<ServerMessage, EventStreamError>>
        + Sink<ClientMessage, Error = EventStreamError>
        + Unpin
{
}

/// Type-erased bidirectional [`EventStream`].
pub type BoxEventStream = Pin<Box<dyn EventStream>>;

/// Outbound port establishing a live event bus stream.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait EventConnector: Send + Sync + 'static {
    async fn connect(&self) -> Result<BoxEventStream, EventStreamError>;
}

/// Active event bus subscription that unsubscribes automatically on drop.
pub struct EventSubscription {
    instance_id: PluginInstanceId,
    bridge: std::sync::Arc<PluginHostBridge>,
    receiver: mpsc::UnboundedReceiver<HostBusEvent>,
}

impl EventSubscription {
    pub(crate) fn new(
        instance_id: PluginInstanceId,
        bridge: std::sync::Arc<PluginHostBridge>,
        receiver: mpsc::UnboundedReceiver<HostBusEvent>,
    ) -> Self {
        Self {
            instance_id,
            bridge,
            receiver,
        }
    }
}

impl Stream for EventSubscription {
    type Item = HostBusEvent;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        Pin::new(&mut self.receiver).poll_next(cx)
    }
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        self.bridge.unsubscribe(self.instance_id);
    }
}
