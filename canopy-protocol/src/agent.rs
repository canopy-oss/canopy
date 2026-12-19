//! Shared wire types for ACP agent sessions and event subscriptions.

pub use canopy_acp::{AgentStreamMessage, SessionUpdate};
use serde::{Deserialize, Serialize};

use crate::{JsonObject, UserId};

/// Event subscription filter for waking an ACP agent session on matching plugin events.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpEventSubscription {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<JsonObject>,
}

/// Parameters for creating a new ACP agent session from a plugin invocation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewAgentSession {
    pub agent_id: UserId,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<serde_json::Value>,
    #[serde(default)]
    pub subscriptions: Vec<AcpEventSubscription>,
}
