import {
  CanopyError,
  CanopyPlugin,
  event,
  field,
  optional,
  param,
  rpc,
  service,
  type AccessPolicy,
  type JsonSchema,
  type PluginInstanceRecord,
  type StoredObject,
} from "@canopy-oss/plugin-sdk/server";

const SELF_PLUGIN_NAME = "@canopy/plugin-workspace";

export class InitialWorkspacePlugin {
  @field("Plugin package name")
  name!: string;

  @field("Initial display title")
  title!: string;

  @optional("Whether this initial entry is pinned and cannot be deleted")
  pinned?: boolean;

  @optional("Configuration passed when creating this initial child plugin")
  config?: Record<string, unknown>;
}

export class WorkspaceConfig {
  @optional("Child plugins created automatically when this workspace is first opened", {
    items: InitialWorkspacePlugin,
  })
  initial_plugins?: InitialWorkspacePlugin[];
}

export interface AllowedPluginDescriptor {
  name: string;
  version: string;
  label?: string;
  description?: string | null;
  config_schema?: JsonSchema | null;
}

export interface WorkspaceFolder {
  id: string;
  name: string;
  created_at: string;
}

export interface WorkspaceEntry {
  name: string;
  pinned: boolean;
  folder_id?: string;
  plugin: {
    instance_id: string;
    name: string;
  };
  created_at: string;
}

export class WorkspaceEvents {
  @event("Emitted when a new child plugin instance is created")
  "workspace.entry_created"!: WorkspaceEntry;

  @event("Emitted when a child plugin instance is deleted")
  "workspace.entry_deleted"!: WorkspaceEntry;

  @event("Emitted when a folder is created")
  "workspace.folder_created"!: WorkspaceFolder;

  @event("Emitted when a folder is deleted")
  "workspace.folder_deleted"!: WorkspaceFolder;
}

interface StoredFolder {
  id: string;
  name: string;
}

const MAX_WORKSPACES = 100;
const FOLDERS_COLLECTION = "folders";

function newFolderId(): string {
  const ts = String(Date.now()).padStart(16, "0");
  const rand = Math.random().toString(36).slice(2, 10);

  return `${ts}-${rand}`;
}

function toFolder(obj: StoredObject<StoredFolder>): WorkspaceFolder {
  return {
    id: obj.value.id,
    name: obj.value.name,
    created_at: obj.createdAt,
  };
}

function toEntry(instance: PluginInstanceRecord): WorkspaceEntry {
  const title =
    typeof instance.metadata?.title === "string" && instance.metadata.title.length > 0
      ? instance.metadata.title
      : instance.plugin;
  const folderId =
    typeof instance.metadata?.folder_id === "string" && instance.metadata.folder_id.length > 0
      ? instance.metadata.folder_id
      : undefined;

  return {
    name: title,
    pinned: instance.metadata?.pinned === true,
    ...(folderId ? { folder_id: folderId } : {}),
    plugin: {
      instance_id: instance.id,
      name: instance.plugin,
    },
    created_at: instance.createdAt,
  };
}

@service("Workspace sidebar navigator managing grouped child plugin spaces", {
  config: WorkspaceConfig,
  events: WorkspaceEvents,
})
export default class WorkspaceService extends CanopyPlugin<{
  config: WorkspaceConfig;
  events: WorkspaceEvents;
}> {
  @rpc("List installed plugin types available in this workspace with their config schemas")
  async allowed_workspace_plugins(): Promise<AllowedPluginDescriptor[]> {
    const installed = await this.runtime.listInstalledPlugins();

    return installed
      .filter((plugin) => plugin.name !== SELF_PLUGIN_NAME)
      .map((plugin) => ({
        name: plugin.name,
        version: plugin.version,
        ...(plugin.displayName ? { label: plugin.displayName } : {}),
        description: plugin.description ?? null,
        config_schema: (plugin.configSchema as JsonSchema | null | undefined) ?? null,
      }));
  }

  @rpc("List folders used to group spaces in this workspace")
  async list_folders(): Promise<WorkspaceFolder[]> {
    const page = await this.runtime.queryObjects<StoredFolder>({
      collectionKey: FOLDERS_COLLECTION,
      limit: MAX_WORKSPACES,
      direction: "asc",
    });

    return page.objects.map(toFolder);
  }

  @rpc("Create a new collapsible folder in this workspace")
  async create_folder(@param("Folder display name") name: string): Promise<WorkspaceFolder> {
    const trimmed = name.trim();

    if (trimmed.length === 0 || trimmed.length > 80) {
      throw CanopyError.invalidArgument("invalid folder name");
    }

    const id = newFolderId();
    const stored = await this.runtime.putObject<StoredFolder>({
      key: { collectionKey: FOLDERS_COLLECTION, rangeKey: id },
      value: { id, name: trimmed },
    });

    const folder = toFolder(stored);
    this.emitEvent("workspace.folder_created", folder);

    return folder;
  }

  @rpc("Delete a folder; spaces inside it remain ungrouped")
  async delete_folder(@param("Folder ID") id: string): Promise<WorkspaceFolder | null> {
    if (!id) {
      throw CanopyError.invalidArgument("invalid folder id");
    }

    const existing = await this.runtime.getObject<StoredFolder>({
      collectionKey: FOLDERS_COLLECTION,
      rangeKey: id,
    });

    if (!existing) {
      return null;
    }

    await this.runtime.deleteObject({
      collectionKey: FOLDERS_COLLECTION,
      rangeKey: id,
    });

    const folder = toFolder(existing);
    this.emitEvent("workspace.folder_deleted", folder);

    return folder;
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
      const installed = await this.runtime.listInstalledPlugins();
      const installedByName = new Map(installed.map((plugin) => [plugin.name, plugin]));
      const createdEntries: WorkspaceEntry[] = [];

      for (const initial of this.config.initial_plugins) {
        if (!installedByName.has(initial.name)) {
          continue;
        }

        const created = await this.runtime.createInstance({
          plugin: initial.name,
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
    @param("Optional folder ID to place the new space inside", { optional: true })
    folder_id?: string,
    @param("Optional user-supplied configuration fields for the child plugin", { optional: true })
    user_config?: Record<string, unknown>,
    @param("Optional access policy for the child plugin instance", { optional: true })
    access?: AccessPolicy,
  ): Promise<WorkspaceEntry> {
    const trimmed = name.trim();

    if (trimmed.length === 0 || trimmed.length > 100) {
      throw CanopyError.invalidArgument("invalid workspace entry name");
    }

    if (plugin_name === SELF_PLUGIN_NAME) {
      throw CanopyError.permissionDenied("workspace plugin cannot be nested inside itself");
    }

    const installed = await this.runtime.listInstalledPlugins();

    const matched = installed.find((plugin) => plugin.name === plugin_name);

    if (!matched) {
      throw CanopyError.notFound("plugin is not installed in this tenant");
    }

    let resolvedAccess: AccessPolicy = access ?? { type: "inherited" };

    if (resolvedAccess.type === "membership") {
      const users = Array.from(new Set([...(resolvedAccess.users ?? []), this.userId]));
      resolvedAccess = {
        type: "membership",
        users,
        ...(resolvedAccess.groups ? { groups: resolvedAccess.groups } : {}),
      };
    }

    const created = await this.runtime.createInstance({
      plugin: matched.name,
      config: user_config ?? {},
      metadata: {
        title: trimmed,
        pinned: false,
        ...(folder_id ? { folder_id } : {}),
      },
    });

    if (resolvedAccess.type !== "inherited") {
      await this.runtime.updateChildAccessPolicy(created.id, resolvedAccess);
    }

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
