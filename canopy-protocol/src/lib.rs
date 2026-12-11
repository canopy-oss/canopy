//! Shared wire protocol types and core identifiers across host, server, and plugins.

pub mod events;
pub mod ids;
pub mod plugin;
pub mod rpc;
pub mod storage;

pub use chrono::{self, DateTime, Utc};
pub use ids::{PluginInstanceId, TenantId, UserId};
pub use plugin::{
    InvalidName, InvalidVersion, NewPluginInstance, PluginIdentity, PluginInstance, PluginName,
    PluginVersion,
};
pub use storage::{
    CollectionKey, CompositeKey, Direction, ObjectQuery, RangeFilter, RangeKey, StorageKeyError,
    StoredObject,
};
pub use uuid;
