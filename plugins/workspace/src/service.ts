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

export type WorkspaceLayout = "sidebar" | "tabs";

export class AllowedWorkspacePlugin {
  @field("Plugin identifier (namespace/name)")
  name!: string;

  @field("Plugin version")
  version!: string;

  @optional("Human-readable label")
  label?: string;

  @optional("Default configuration passed when creating this child plugin")
  config?: Record<string, unknown>;
}

export class InitialWorkspacePlugin {
  @field("Plugin identifier (namespace/name)")
  name!: string;

  @field("Plugin version")
  version!: string;

  @field("Initial display title")
  title!: string;

  @optional("Whether this initial entry is pinned and cannot be deleted")
  pinned?: boolean;

  @optional("Configuration passed when creating this initial child plugin")
  config?: Record<string, unknown>;
}

export class WorkspaceConfig {
  @optional("Container layout style", { enum: ["sidebar", "tabs"] })
  layout?: WorkspaceLayout;

  @optional("Child plugins created automatically when this workspace is first opened", {
    items: InitialWorkspacePlugin,
  })
  initial_plugins?: InitialWorkspacePlugin[];

  @optional("Plugin types allowed in this workspace", { items: AllowedWorkspacePlugin })
  plugins?: AllowedWorkspacePlugin[];
}

export interface WorkspaceEntry {
  name: string;
  pinned: boolean;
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
    pinned: instance.metadata?.pinned === true,
    plugin: {
      instance_id: instance.id,
      name: instance.plugin.name,
      version: instance.plugin.version,
    },
    created_at: instance.createdAt,
  };
}

@service("Workspace container managing child plugin instances in a sidebar or tab bar", {
  config: WorkspaceConfig,
  events: WorkspaceEvents,
})
export default class WorkspaceService extends CanopyPlugin<{
  config: WorkspaceConfig;
  events: WorkspaceEvents;
}> {
  @rpc("Get the configured layout mode for this workspace (sidebar or tabs)")
  async workspace_layout(): Promise<WorkspaceLayout> {
    return this.config?.layout === "tabs" ? "tabs" : "sidebar";
  }

  @rpc("List plugin types allowed in this workspace")
  async allowed_workspace_plugins(): Promise<AllowedWorkspacePlugin[]> {
    return Array.isArray(this.config?.plugins) ? this.config.plugins : [];
  }

  @rpc("List child plugin instances in this workspace")
  async list_workspaces(): Promise<WorkspaceEntry[]> {
    const page = await this.runtime.listChildren({
      limit: MAX_WORKSPACES,
    });

    if (
      page.children.length === 0 &&
      Array.isArray(this.config?.initial_plugins) &&
      this.config.initial_plugins.length > 0
    ) {
      const createdEntries: WorkspaceEntry[] = [];

      for (const initial of this.config.initial_plugins) {
        const created = await this.runtime.createInstance({
          plugin: { name: initial.name, version: initial.version },
          config: initial.config ?? {},
          metadata: {
            title: initial.title,
            pinned: initial.pinned === true,
          },
        });

        const entry = toEntry(created);
        this.emitEvent("workspace.entry_created", entry);
        createdEntries.push(entry);
      }

      return createdEntries;
    }

    return page.children.map(toEntry);
  }

  @rpc("Create a new child plugin instance")
  async create(
    @param("Display name for the workspace entry") name: string,
    @param("Plugin name") plugin_name: string,
    @param("Plugin version") plugin_version: string,
    @param("Optional template label when multiple templates share a plugin identity", {
      optional: true,
    })
    template_label?: string,
  ): Promise<WorkspaceEntry> {
    const trimmed = name.trim();

    if (trimmed.length === 0 || trimmed.length > 100) {
      throw CanopyError.invalidArgument("invalid workspace entry name");
    }

    const allowedPlugins = Array.isArray(this.config?.plugins) ? this.config.plugins : [];

    const matched =
      allowedPlugins.find(
        (plugin) =>
          plugin.name === plugin_name &&
          plugin.version === plugin_version &&
          (template_label === undefined || plugin.label === template_label),
      ) ??
      allowedPlugins.find(
        (plugin) => plugin.name === plugin_name && plugin.version === plugin_version,
      );

    if (!matched) {
      throw CanopyError.permissionDenied("plugin is not allowed in this workspace");
    }

    const created = await this.runtime.createInstance({
      plugin: { name: plugin_name, version: plugin_version },
      config: matched.config ?? {},
      metadata: { title: trimmed, pinned: false },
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

    const existing = await this.runtime.getChildInstance(instance_id);

    if (existing?.metadata?.pinned === true) {
      throw CanopyError.permissionDenied("cannot delete a pinned workspace entry");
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
