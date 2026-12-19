use canopy_plugin::runtime::{
    ChildQuery, PluginIdentity, PluginInstance, PluginInstanceId, PluginName, PluginVersion,
};
use canopy_plugin::{ChildCursor, prelude::*};

use crate::protocol::{
    AllowedWorkspacePlugin, WorkspaceApi, WorkspaceConfig, WorkspaceEntry, WorkspaceError,
    WorkspaceEvent, WorkspacePage,
};

struct WorkspacePlugin;

impl From<PluginInstance> for WorkspaceEntry {
    fn from(instance: PluginInstance) -> Self {
        let name = instance
            .metadata
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or(instance.identity.name.as_str())
            .to_owned();

        let created_at = instance.created_at.to_rfc3339();

        Self {
            name,
            plugin: instance.into(),
            created_at,
        }
    }
}

impl WorkspaceApi for WorkspacePlugin {
    async fn allowed_workspace_plugins(
        ctx: &mut RpcContext<WorkspaceConfig>,
    ) -> RpcResult<Vec<AllowedWorkspacePlugin>, WorkspaceError> {
        Ok(ctx.config().plugins.clone())
    }

    async fn list_workspaces(
        ctx: &mut RpcContext<WorkspaceConfig>,
        limit: std::num::NonZeroU16,
        after: Option<ChildCursor>,
    ) -> RpcResult<WorkspacePage, WorkspaceError> {
        let page = ctx
            .runtime()
            .list_children(ChildQuery {
                plugin: None,
                after,
                limit,
            })
            .await?;

        Ok(WorkspacePage {
            entries: page.children.into_iter().map(Into::into).collect(),
            next: page.next,
        })
    }

    async fn create(
        ctx: &mut RpcContext<WorkspaceConfig>,
        name: String,
        plugin_name: String,
        plugin_version: String,
    ) -> RpcResult<WorkspaceEntry, WorkspaceError> {
        let name = name.trim();

        if name.is_empty() || name.chars().count() > 100 {
            return Err(WorkspaceError::InvalidName.into());
        }

        let allowed = ctx
            .config()
            .plugins
            .iter()
            .any(|plugin| plugin.name == plugin_name && plugin.version == plugin_version);

        if !allowed {
            return Err(WorkspaceError::PluginNotAllowed.into());
        }

        let runtime = ctx.runtime();

        let identity = PluginIdentity::new(
            PluginName::new(&plugin_name)?,
            PluginVersion::new(&plugin_version)?,
        );

        let created = runtime
            .create_instance_with_metadata(
                identity,
                &serde_json::json!({}),
                &serde_json::json!({ "title": name }),
            )
            .await?;

        let entry: WorkspaceEntry = created.into();

        ctx.emit_event(
            &WorkspaceEvent::EntryCreated(entry.clone()),
            EmitOptions::default(),
        )?;

        Ok(entry)
    }

    async fn delete(
        ctx: &mut RpcContext<WorkspaceConfig>,
        instance_id: String,
    ) -> RpcResult<Option<WorkspaceEntry>, WorkspaceError> {
        let instance_id = instance_id
            .parse::<PluginInstanceId>()
            .map_err(|_| WorkspaceError::InvalidEntryId)?;

        let deleted: Option<WorkspaceEntry> = ctx
            .runtime()
            .delete_child_instance(instance_id)
            .await?
            .map(Into::into);

        if let Some(entry) = &deleted {
            ctx.emit_event(
                &WorkspaceEvent::EntryDeleted(entry.clone()),
                EmitOptions::default(),
            )?;
        }

        Ok(deleted)
    }
}

canopy_plugin::export_service!(WorkspacePlugin, WorkspaceApi);
