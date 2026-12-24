use canopy_plugin::host::{
    HOST_CALL_GET_USERS, HOST_CALL_LIST_USERS, HOST_CALL_LIVE_CLOSE, HOST_CALL_LIVE_MUTATE,
    HOST_CALL_LIVE_OPEN, HOST_CALL_LIVE_PRESENCE, HOST_CALL_LIVE_REDO, HOST_CALL_LIVE_UNDO,
    HOST_CALL_MOUNT_SURFACE, HOST_CALL_RPC, HOST_CALL_UNMOUNT_SURFACE,
};
use serde_json::json;

/// Default host capabilities granted by Canopy hosts to untrusted plugin frontends.
pub const DEFAULT_PLUGIN_CAPABILITIES: &[&str] = &[
    HOST_CALL_RPC,
    HOST_CALL_MOUNT_SURFACE,
    HOST_CALL_UNMOUNT_SURFACE,
    HOST_CALL_GET_USERS,
    HOST_CALL_LIST_USERS,
    HOST_CALL_LIVE_OPEN,
    HOST_CALL_LIVE_CLOSE,
    HOST_CALL_LIVE_MUTATE,
    HOST_CALL_LIVE_UNDO,
    HOST_CALL_LIVE_REDO,
    HOST_CALL_LIVE_PRESENCE,
];

/// Host capabilities required by Canopy's first-party shell frontend.
pub const SHELL_CAPABILITIES: &[&str] = &[
    "canopy.shell.setTheme",
    "canopy.shell.login",
    "canopy.shell.logout",
    "canopy.shell.consent",
    "canopy.shell.selectProfile",
    "canopy.shell.addProfile",
];

/// Serializes a list of host capabilities into the JSON format accepted by NSH `Bundle`.
pub fn capabilities_json<S: AsRef<str>>(capabilities: &[S]) -> String {
    let caps: Vec<&str> = capabilities.iter().map(AsRef::as_ref).collect();

    json!({ "host": caps }).to_string()
}
