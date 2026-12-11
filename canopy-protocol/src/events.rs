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

#[derive(Debug, thiserror::Error)]
pub enum EventStreamError {}
