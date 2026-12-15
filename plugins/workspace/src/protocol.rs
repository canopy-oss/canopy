use canopy_plugin::{ChildCursor, PluginDescription};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedWorkspacePlugin {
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
    pub plugins: Vec<AllowedWorkspacePlugin>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    pub name: String,
    pub plugin: PluginDescription,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePage {
    pub entries: Vec<WorkspaceEntry>,
    pub next: Option<ChildCursor>,
}

#[canopy_plugin::error]
pub enum WorkspaceError {
    #[canopy_error(
        message = "Name must be between 1 and 100 characters",
        code = InvalidArgument
    )]
    InvalidName,
    #[canopy_error(
        message = "Selected plugin is not available in this workspace",
        code = InvalidArgument
    )]
    PluginNotAllowed,
    #[canopy_error(message = "Invalid workspace entry ID", code = InvalidArgument)]
    InvalidEntryId,
}

#[canopy_plugin::event(prefix = "workspace")]
pub enum WorkspaceEvent {
    EntryCreated(WorkspaceEntry),
    EntryDeleted(WorkspaceEntry),
}

#[canopy_plugin::service(
    config = WorkspaceConfig,
    description = "Organizes child plugin instances within a workspace"
)]
pub trait WorkspaceApi {
    #[canopy_function(
        description = "List the plugin types (name, version, label) that are allowed to be created as children in this workspace"
    )]
    async fn allowed_workspace_plugins() -> Result<Vec<AllowedWorkspacePlugin>, WorkspaceError>;

    #[canopy_function(description = "List visible child plugin instances in this workspace")]
    async fn list_workspaces(
        #[canopy_parameter(description = "Maximum number of entries to return")]
        limit: std::num::NonZeroU16,
        #[canopy_parameter(
            description = "Omit to start from the first page; pass previous next cursor to paginate"
        )]
        after: Option<ChildCursor>,
    ) -> Result<WorkspacePage, WorkspaceError>;

    #[canopy_function(description = "Create a new child plugin instance inside this workspace")]
    async fn create(
        #[canopy_parameter(description = "Display title for the new entry (1 to 100 characters)")]
        name: String,
        #[canopy_parameter(
            description = "Plugin name from allowed_workspace_plugins (for example canopy/todo)"
        )]
        plugin_name: String,
        #[canopy_parameter(description = "Plugin version from allowed_workspace_plugins")]
        plugin_version: String,
    ) -> Result<WorkspaceEntry, WorkspaceError>;

    #[canopy_function(
        description = "Permanently delete a child plugin instance and its descendants"
    )]
    async fn delete(
        #[canopy_parameter(description = "Plugin instance_id of the entry to delete")]
        instance_id: String,
    ) -> Result<Option<WorkspaceEntry>, WorkspaceError>;
}
