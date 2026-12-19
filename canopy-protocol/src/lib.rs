//! Shared wire protocol types and core identifiers across host, server, and plugins.

pub mod agent;
pub mod api_scope;
pub mod events;
pub mod ids;
pub mod plugin;
pub mod rpc;
pub mod storage;

pub use agent::{AcpEventSubscription, AgentStreamMessage, NewAgentSession, SessionUpdate};
pub use api_scope::{ApiScope, McpScope, Scope};
pub use chrono::{self, DateTime, Utc};
pub use ids::{
    AcpSessionId, AcpSubscriptionId, ApiTokenId, GroupId, PluginInstanceId, TenantId, UserId,
};
pub use plugin::{
    ChildCursor, ChildPage, ChildQuery, InvalidName, InvalidVersion, JsonObject, NewPluginInstance,
    PluginDescription, PluginIdentity, PluginInstance, PluginName, PluginPolicy, PluginVersion,
};
pub use rpc::{
    AdditionalProperties, CanopyParameter, EnumVariantSchema, MethodDescriptor, ParameterSchema,
    PluginApiManifest, SchemaType,
};
pub use storage::{
    CollectionKey, CompositeKey, Direction, ObjectCursor, ObjectPage, ObjectQuery, RangeFilter,
    RangeKey, StorageKeyError, StoredObject,
};
pub use uuid;

/// OAuth client identifier of the native Canopy CLI.
pub const CLI_CLIENT_ID: &str = "canopy-cli";
