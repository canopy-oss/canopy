use canopy_plugin::prelude::*;
use canopy_plugin::runtime::{
    CollectionKey, CompositeKey, Direction, ObjectQuery, PluginIdentity, PluginInstanceId,
    PluginName, PluginVersion, RangeKey, StoredObject,
};
use serde::{Deserialize, Serialize};

use crate::protocol::{
    WorkspaceApi, WorkspaceConfig, WorkspaceEntry, WorkspaceError, WorkspaceEvent, WorkspaceState,
};

struct WorkspacePlugin;

#[derive(Serialize, Deserialize)]
struct StoredEntry {
    id: String,
    name: String,
    plugin_name: String,
    plugin_version: String,
}

fn collection() -> CollectionKey {
    CollectionKey::new("entries").expect("static collection key")
}

fn entry_key(id: &str) -> RpcResult<CompositeKey, WorkspaceError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(WorkspaceError::InvalidEntryId.into());
    }

    Ok(CompositeKey::new(collection(), Some(RangeKey::new(id)?)))
}

impl From<StoredObject<StoredEntry>> for WorkspaceEntry {
    fn from(object: StoredObject<StoredEntry>) -> Self {
        Self {
            id: object.value.id,
            name: object.value.name,
            plugin_name: object.value.plugin_name,
            plugin_version: object.value.plugin_version,
            created_at: object.created_at.to_rfc3339(),
        }
    }
}

impl WorkspaceApi for WorkspacePlugin {
    async fn list(
        ctx: &mut RpcContext<WorkspaceConfig>,
    ) -> RpcResult<WorkspaceState, WorkspaceError> {
        let objects = ctx
            .runtime()
            .query_objects::<StoredEntry>(ObjectQuery {
                collection_key: collection(),
                range: None,
                limit: 200,
                direction: Direction::Asc,
            })
            .await?;

        let mut entries: Vec<WorkspaceEntry> = objects.into_iter().map(Into::into).collect();

        entries.sort_by(|left, right| left.created_at.cmp(&right.created_at));

        Ok(WorkspaceState {
            available_plugins: ctx.config().plugins.clone(),
            entries,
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
            .create_instance(identity, &serde_json::json!({}))
            .await?;

        let created_id = created.id.to_string();

        let stored = StoredEntry {
            id: created_id.clone(),
            name: name.to_owned(),
            plugin_name,
            plugin_version,
        };

        let object = runtime.put_object(entry_key(&created_id)?, &stored).await?;
        let entry: WorkspaceEntry = object.into();

        ctx.emit_event(&WorkspaceEvent::EntryCreated(entry.clone()))?;

        Ok(entry)
    }

    async fn delete(
        ctx: &mut RpcContext<WorkspaceConfig>,
        id: String,
    ) -> RpcResult<Option<WorkspaceEntry>, WorkspaceError> {
        let instance_id = id
            .parse::<PluginInstanceId>()
            .map_err(|_| WorkspaceError::InvalidEntryId)?;

        let runtime = ctx.runtime();

        let entry: Option<WorkspaceEntry> = runtime
            .delete_object::<StoredEntry>(entry_key(&id)?)
            .await?
            .map(Into::into);

        if let Some(entry) = &entry {
            runtime.delete_instance(instance_id).await?;
            ctx.emit_event(&WorkspaceEvent::EntryDeleted(entry.clone()))?;
        }

        Ok(entry)
    }
}

canopy_plugin::export_service!(WorkspacePlugin, WorkspaceApi);
