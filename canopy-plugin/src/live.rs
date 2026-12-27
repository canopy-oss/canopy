//! LiveObject wire DTOs shared between Rust hosts, QuickJS server runtime, and `@canopy-oss/plugin-sdk`.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use canopy_live_crdt::{
    ContainerAddress, ContainerKind, LiveContainerDiff, LiveDiffBatch, LiveDiffKind,
    LiveDiffOrigin, LiveListDiffItem, LiveOp, LiveTextDelta, LiveTreeDiffItem, PathSegment,
};

/// Request payload for `ctx.runtime.createLiveObject`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CreateLiveObjectRequest {
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub name: Option<String>,
    pub kind: String,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub initial: Option<Vec<LiveOp>>,
}

/// Request payload for `ctx.runtime.getOrCreateLiveObject`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GetOrCreateLiveObjectRequest {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub initial: Option<Vec<LiveOp>>,
}

/// Lookup reference by ID or name for `ctx.runtime.getLiveObject`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveObjectRefWire {
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub id: Option<String>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub name: Option<String>,
}

/// Stored LiveObject metadata record returned by `ctx.runtime`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveObjectRecordWire {
    pub id: String,
    pub plugin_instance_id: String,
    pub name: Option<String>,
    pub kind: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub latest_seq: u64,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub byte_size: u64,
    pub created_at: String,
    pub updated_at: String,
    pub created_by: String,
    pub updated_by: String,
}

/// Pagination cursor for `ctx.runtime.listLiveObjects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveObjectCursorWire {
    pub created_at: String,
    pub id: String,
}

/// Request payload for `ctx.runtime.listLiveObjects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveObjectQueryRequest {
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub kind: Option<String>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub after: Option<LiveObjectCursorWire>,
    pub limit: u16,
}

/// Page of LiveObject records returned by `ctx.runtime.listLiveObjects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveObjectPageWire {
    pub objects: Vec<LiveObjectRecordWire>,
    pub next: Option<LiveObjectCursorWire>,
}

/// Materialized JSON snapshot returned by `ctx.runtime.readLiveObject`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveObjectSnapshotWire {
    pub id: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub seq: u64,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "unknown"))]
    pub value: Value,
}

/// Response returned by `ctx.runtime.mutateLiveObject`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MutateLiveObjectResponse {
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub seq: u64,
    pub created_tree_nodes: HashMap<String, String>,
}

/// Synchronization state of an open client LiveObject handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum LiveSyncStateWire {
    Loading,
    Synced,
    Offline,
    Error,
    Closed,
}

/// Request payload for `canopy.live.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveOpenRequest {
    pub object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub handle_id: Option<String>,
}

/// Response payload resolved by `canopy.live.open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveOpenResponse {
    pub handle_id: String,
    pub object_id: String,
    pub writable: bool,
    pub pending_writes: bool,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub seq: u64,
    pub sync_state: LiveSyncStateWire,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "unknown"))]
    pub snapshot: Value,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "Record<string, unknown>"))]
    pub presence: BTreeMap<String, Value>,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Request payload for `canopy.live.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveCloseRequest {
    pub handle_id: String,
}

/// Request payload for `canopy.live.mutate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveMutateRequest {
    pub handle_id: String,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub tx_id: Option<u32>,
    pub ops: Vec<LiveOp>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub undo_group: Option<String>,
}

/// Request payload for `canopy.live.undo` and `canopy.live.redo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveUndoRedoRequest {
    pub handle_id: String,
}

/// Response payload resolved by `canopy.live.undo` and `canopy.live.redo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveUndoRedoResponse {
    pub applied: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Request payload for `canopy.live.presence`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LivePresenceRequest {
    pub handle_id: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "unknown"))]
    pub state: Value,
}

/// Event payload pushed via `canopy.live.diff`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveDiffEventPayload {
    pub handle_id: String,
    pub batch: LiveDiffBatch,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(as = "Option<HashMap<String, String>>", optional)
    )]
    pub created_tree_nodes: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, type = "unknown"))]
    pub reset_snapshot: Option<Value>,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Event payload pushed via `canopy.live.presenceEvent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LivePresenceEventPayload {
    pub handle_id: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "Record<string, unknown>"))]
    pub peers: BTreeMap<String, Value>,
}

/// Event payload pushed via `canopy.live.state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveStateEventPayload {
    pub handle_id: String,
    pub state: LiveSyncStateWire,
    pub writable: bool,
    pub pending_writes: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub error: Option<String>,
}
