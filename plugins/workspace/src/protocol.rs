use canopy_plugin::{ChildCursor, prelude::*};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailablePlugin {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[cfg(feature = "server")]
#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    #[serde(default)]
    pub plugins: Vec<AvailablePlugin>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    pub id: String,
    pub name: String,
    pub plugin_name: String,
    pub plugin_version: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceState {
    pub available_plugins: Vec<AvailablePlugin>,
    pub entries: Vec<WorkspaceEntry>,
    pub next: Option<ChildCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, CanopyPluginError)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceError {
    #[rpc_error("Name must be between 1 and 100 characters", InvalidArgument)]
    InvalidName,
    #[rpc_error("Selected plugin is not available in this workspace", InvalidArgument)]
    PluginNotAllowed,
    #[rpc_error("Invalid workspace entry ID", InvalidArgument)]
    InvalidEntryId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", content = "payload")]
pub enum WorkspaceEvent {
    #[serde(rename = "workspace.entry_created")]
    EntryCreated(WorkspaceEntry),
    #[serde(rename = "workspace.entry_deleted")]
    EntryDeleted(WorkspaceEntry),
}

#[canopy_plugin::service(config = WorkspaceConfig)]
pub trait WorkspaceApi {
    async fn list(
        limit: std::num::NonZeroU16,
        after: Option<ChildCursor>,
    ) -> Result<WorkspaceState, WorkspaceError>;
    async fn create(
        name: String,
        plugin_name: String,
        plugin_version: String,
    ) -> Result<WorkspaceEntry, WorkspaceError>;
    async fn delete(id: String) -> Result<Option<WorkspaceEntry>, WorkspaceError>;
}
