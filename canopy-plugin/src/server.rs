//! QuickJS server runtime wire DTOs shared between `canopy-plugin-executor-quickjs` and `@canopy-oss/plugin-sdk`.

use canopy_protocol::JsonObject;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Collection key with an optional range key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CompositeKeyWire {
    pub collection_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub range_key: Option<String>,
}

/// Request payload for `ctx.runtime.putObject`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PutObjectRequest {
    pub key: CompositeKeyWire,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "unknown"))]
    pub value: Value,
}

/// Stored object record returned by `ctx.runtime` storage operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StoredObjectWire {
    pub key: CompositeKeyWire,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub revision: u64,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub created_by: String,
    pub updated_by: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "unknown"))]
    pub value: Value,
}

/// Inclusive start and exclusive end bounds for range-key queries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RangeFilterWire {
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub start: Option<String>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub end: Option<String>,
}

/// Pagination cursor for object queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ObjectCursorWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub range_key: Option<String>,
}

/// Sort direction for `ctx.runtime.queryObjects`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum QueryDirection {
    #[default]
    Asc,
    Desc,
}

/// Request payload for `ctx.runtime.queryObjects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ObjectQueryRequest {
    pub collection_key: String,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub range: Option<RangeFilterWire>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub after: Option<ObjectCursorWire>,
    pub limit: u16,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub direction: Option<QueryDirection>,
}

/// Page of objects returned by `ctx.runtime.queryObjects`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ObjectPageWire {
    pub objects: Vec<StoredObjectWire>,
    pub next: Option<ObjectCursorWire>,
}

/// Installed plugin summary returned by `ctx.runtime.listInstalledPlugins`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct InstalledPluginWire {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, type = "Record<string, unknown> | null")
    )]
    pub config_schema: Option<Value>,
}

/// Request payload for `ctx.runtime.createInstance`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NewPluginInstanceRequest {
    pub plugin: String,
    #[serde(default)]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, type = "Record<string, unknown> | null")
    )]
    pub config: Option<JsonObject>,
    #[serde(default)]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, type = "Record<string, unknown> | null")
    )]
    pub metadata: Option<JsonObject>,
}

/// Installed plugin instance record returned by `ctx.runtime`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PluginInstanceRecord {
    pub id: String,
    pub plugin: String,
    pub parent: Option<String>,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "Record<string, unknown>"))]
    pub config: JsonObject,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "Record<string, unknown>"))]
    pub metadata: JsonObject,
    pub created_at: String,
    pub updated_at: String,
    pub created_by: String,
    pub updated_by: String,
}

/// Pagination cursor for `ctx.runtime.listChildren`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ChildCursorWire {
    pub created_at: String,
    pub id: String,
}

/// Request payload for `ctx.runtime.listChildren`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ChildQueryRequest {
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub plugin: Option<String>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub after: Option<ChildCursorWire>,
    pub limit: u16,
}

/// Page of child plugin instances returned by `ctx.runtime.listChildren`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ChildPageWire {
    pub children: Vec<PluginInstanceRecord>,
    pub next: Option<ChildCursorWire>,
}

/// Access policy for child instances and emitted plugin events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AccessPolicyWire {
    Inherited,
    Public,
    Membership {
        #[serde(default)]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        users: Option<Vec<String>>,
        #[serde(default)]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        groups: Option<Vec<String>>,
    },
}

/// Event subscription attached to an ACP agent session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AcpEventSubscriptionWire {
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub event_name: Option<String>,
    #[serde(default)]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, type = "Record<string, unknown> | null")
    )]
    pub filter: Option<JsonObject>,
}

/// Request payload for `ctx.runtime.createAgentSession`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NewAgentSessionRequest {
    pub agent_id: String,
    pub prompt: String,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, type = "unknown"))]
    pub context: Option<Value>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub subscriptions: Option<Vec<AcpEventSubscriptionWire>>,
}
