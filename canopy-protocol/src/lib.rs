//! Shared wire protocol types and core identifiers across host, server, and plugins.

pub mod api_scope;
pub mod events;
pub mod ids;
pub mod live;
pub mod plugin;
pub mod plugin_file_path;
pub mod rpc;

pub use api_scope::{ApiScope, McpScope, Scope};
pub use chrono::{self, DateTime, Utc};
pub use ids::{
    AcpSessionId, AcpSubscriptionId, ApiTokenId, GroupId, LiveObjectId, PluginInstanceId, TenantId,
    UserId, WebhookId,
};
pub use live::{
    InvalidLiveObjectKind, InvalidLiveObjectName, LIVE_PROTOCOL_VERSION, LiveClientMessage,
    LiveCloseReason, LiveErrorCode, LiveFrameError, LiveObjectKind, LiveObjectName, LiveOpenSync,
    LiveServerMessage,
};
pub use plugin::{
    InvalidDigest, InvalidName, InvalidVersion, JsonObject, PluginDigest, PluginName, PluginPolicy,
    PluginVersion,
};
pub use plugin_file_path::{InvalidFilePath, PluginFilePath};
pub use rpc::{
    AdditionalProperties, EnumVariantSchema, EventDescriptor, MethodDescriptor, ParameterSchema,
    PluginApiManifest, SchemaType,
};
pub use uuid;

/// OAuth client identifier of the native Canopy CLI.
pub const CLI_CLIENT_ID: &str = "canopy-cli";

/// OAuth client identifier of the native Canopy desktop app.
pub const DESKTOP_CLIENT_ID: &str = "canopy-desktop";

/// OAuth client identifier of the native Canopy mobile app (iOS and Android).
pub const MOBILE_CLIENT_ID: &str = "canopy-mobile";
