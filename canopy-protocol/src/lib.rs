//! Shared wire protocol types and core identifiers across host, server, and plugins.

pub mod events;
pub mod ids;
pub mod rpc;

pub use ids::{PluginInstanceId, TenantId, UserId};
