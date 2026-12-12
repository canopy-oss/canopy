//! Shared event bus and WebSocket wire types.

use serde::{Deserialize, Serialize};

use crate::PluginInstanceId;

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

/// Inbound client command over the event WebSocket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Subscribe { instance_id: PluginInstanceId },
    Unsubscribe { instance_id: PluginInstanceId },
}

/// Outbound server message over the event WebSocket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Subscribed { instance_id: PluginInstanceId },
    Unsubscribed { instance_id: PluginInstanceId },
    Event(Event),
    Error { message: String },
}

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

/// Transport or serialization error on the event WebSocket stream.
#[derive(Debug, thiserror::Error)]
pub enum EventStreamError {
    #[error(transparent)]
    Transport(#[from] anyhow::Error),
}
