//! Host-channel message names and wire DTOs shared between Canopy hosts and `@canopy/plugin-sdk/client`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::user::UserProfileWire;

pub const HOST_CALL_RPC: &str = "canopy.rpc";
pub const HOST_CALL_MOUNT_SURFACE: &str = "canopy.mountSurface";
pub const HOST_CALL_UNMOUNT_SURFACE: &str = "canopy.unmountSurface";
pub const HOST_CALL_GET_USERS: &str = "canopy.users.get";
pub const HOST_CALL_LIST_USERS: &str = "canopy.users.list";
pub const HOST_CALL_SET_RAIL_HIDDEN: &str = "canopy.setRailHidden";
pub const HOST_CALL_LIVE_OPEN: &str = "canopy.live.open";
pub const HOST_CALL_LIVE_CLOSE: &str = "canopy.live.close";
pub const HOST_CALL_LIVE_MUTATE: &str = "canopy.live.mutate";
pub const HOST_CALL_LIVE_UNDO: &str = "canopy.live.undo";
pub const HOST_CALL_LIVE_REDO: &str = "canopy.live.redo";
pub const HOST_CALL_LIVE_PRESENCE: &str = "canopy.live.presence";
pub const HOST_EVENT_THEME: &str = "canopy.theme";
pub const HOST_EVENT_PLUGIN: &str = "canopy.event";
pub const HOST_EVENT_LINK_STATE: &str = "canopy.linkState";
pub const HOST_EVENT_LIVE_DIFF: &str = "canopy.live.diff";
pub const HOST_EVENT_LIVE_PRESENCE: &str = "canopy.live.presenceEvent";
pub const HOST_EVENT_LIVE_STATE: &str = "canopy.live.state";
pub const PLUGIN_SURFACE_COMPONENT: &str = "canopy.plugin-surface";

/// Connection state of the host event bus link for a mounted plugin instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HostLinkStateWire {
    Connected,
    Disconnected,
}

/// Link state update pushed via `canopy.linkState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HostLinkStatePayload {
    pub state: HostLinkStateWire,
}

/// Light, dark, or system color scheme advertised by a Canopy host theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum ThemeAppearance {
    System,
    Dark,
    Light,
}

/// Theme CSS custom properties pushed to plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CanopyThemeCssVars {
    pub theme: BTreeMap<String, String>,
    pub light: BTreeMap<String, String>,
    pub dark: BTreeMap<String, String>,
}

/// Theme payload pushed via `canopy.theme` and initial `host.params.theme`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CanopyTheme {
    pub name: String,
    pub appearance: ThemeAppearance,
    pub css_vars: CanopyThemeCssVars,
}

/// Initial parameters injected into `host.params` for mounted plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CanopyHostParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub theme: Option<CanopyTheme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub link_state: Option<HostLinkStateWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub current_user: Option<UserProfileWire>,
}

/// Request payload for `canopy.mountSurface`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MountSurfaceRequest {
    pub instance_id: String,
    pub name: String,
    pub version: String,
}

/// Response payload resolved by `canopy.mountSurface`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MountSurfaceResponse {
    pub surface_id: String,
}

/// Request payload for `canopy.unmountSurface`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UnmountSurfaceRequest {
    pub surface_id: String,
}

/// Request payload for `canopy.rpc`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RpcCallRequest {
    pub function: String,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, type = "unknown"))]
    pub data: Value,
}

/// Live plugin event pushed via `canopy.event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PluginEventPayload {
    pub name: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "unknown"))]
    pub payload: Value,
}

/// Request payload for `canopy.users.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GetUsersRequest {
    pub ids: Vec<String>,
}

/// Response payload resolved by `canopy.users.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GetUsersResponse {
    pub users: Vec<UserProfileWire>,
}

/// Request payload for `canopy.setRailHidden`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SetRailHiddenRequest {
    pub hidden: bool,
}

/// Standard acknowledgment resolved by host lifecycle calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HostAck {
    pub ok: bool,
}
