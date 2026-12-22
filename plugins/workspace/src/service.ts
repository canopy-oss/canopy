import {
  CanopyError,
  CanopyPlugin,
  event,
  field,
  optional,
  param,
  rpc,
  service,
  type PluginInstanceRecord,
} from "@canopy/plugin-sdk/server";

export class AllowedWorkspacePlugin {
  @field("Plugin identifier (namespace/name)")
  name!: string;

  @field("Plugin version")
  version!: string;

  @optional("Human-readable label")
  label?: string;
}

export class WorkspaceConfig {
  @optional("Plugin types allowed in this workspace", { items: AllowedWorkspacePlugin })
  plugins?: AllowedWorkspacePlugin[];
}

export interface WorkspaceEntry {
  name: string;
  plugin: {
    instance_id: string;
    name: string;
    version: string;
  };
  created_at: string;
}

export class WorkspaceEvents {
  @event("Emitted when a new child plugin instance is created")
  "workspace.entry_created"!: WorkspaceEntry;

  @event("Emitted when a child plugin instance is deleted")
  "workspace.entry_deleted"!: WorkspaceEntry;
}

const MAX_WORKSPACES = 100;

function toEntry(instance: PluginInstanceRecord): WorkspaceEntry {
  const title =
    typeof instance.metadata?.title === "string" && instance.metadata.title.length > 0
      ? instance.metadata.title
      : instance.plugin.name;

  return {
    name: title,
    plugin: {
      instance_id: instance.id,
      name: instance.plugin.name,
      version: instance.plugin.version,
    },
    created_at: instance.createdAt,
  };
}

@service("Workspace container managing child plugin instances", {
  config: WorkspaceConfig,
  events: WorkspaceEvents,
})
export default class WorkspaceService extends CanopyPlugin<{
  config: WorkspaceConfig;
  events: WorkspaceEvents;
}> {
  @rpc("List plugin types allowed in this workspace")
  async allowed_workspace_plugins(): Promise<AllowedWorkspacePlugin[]> {
    return Array.isArray(this.config?.plugins) ? this.config.plugins : [];
  }

  @rpc("List child plugin instances in this workspace")
  async list_workspaces(): Promise<WorkspaceEntry[]> {
    const page = await this.runtime.listChildren({
      limit: MAX_WORKSPACES,
    });

    return page.children.map(toEntry);
  }

  @rpc("Create a new child plugin instance")
  async create(
    @param("Display name for the workspace entry") name: string,
    @param("Plugin name") plugin_name: string,
    @param("Plugin version") plugin_version: string,
  ): Promise<WorkspaceEntry> {
    const trimmed = name.trim();

    if (trimmed.length === 0 || trimmed.length > 100) {
      throw CanopyError.invalidArgument("invalid workspace entry name");
    }

    const allowedPlugins = Array.isArray(this.config?.plugins) ? this.config.plugins : [];

    const allowed = allowedPlugins.some(
      (plugin) => plugin.name === plugin_name && plugin.version === plugin_version,
    );

    if (!allowed) {
      throw CanopyError.permissionDenied("plugin is not allowed in this workspace");
    }

    const created = await this.runtime.createInstance({
      plugin: { name: plugin_name, version: plugin_version },
      config: {},
      metadata: { title: trimmed },
    });

    const entry = toEntry(created);
    this.emitEvent("workspace.entry_created", entry);

    return entry;
  }

  @rpc("Delete a child plugin instance by ID")
  async delete(@param("Child plugin instance ID") instance_id: string): Promise<WorkspaceEntry | null> {
    if (!instance_id) {
      throw CanopyError.invalidArgument("invalid entry id");
    }

    const deleted = await this.runtime.deleteChildInstance(instance_id);

    if (!deleted) {
      return null;
    }

    const entry = toEntry(deleted);
    this.emitEvent("workspace.entry_deleted", entry);

    return entry;
  }
}
