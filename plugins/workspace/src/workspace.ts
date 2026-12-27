import type { ServiceEvent } from "@canopy-oss/plugin-sdk/client";
import type WorkspaceService from "./service";
import type { WorkspaceEntry, WorkspaceFolder } from "./service";

function compareEntries(a: WorkspaceEntry, b: WorkspaceEntry): number {
  if (a.pinned !== b.pinned) {
    return a.pinned ? -1 : 1;
  }

  if (a.created_at !== b.created_at) {
    return a.created_at < b.created_at ? -1 : 1;
  }

  return a.plugin.instance_id < b.plugin.instance_id
    ? -1
    : a.plugin.instance_id > b.plugin.instance_id
      ? 1
      : 0;
}

function compareFolders(a: WorkspaceFolder, b: WorkspaceFolder): number {
  if (a.created_at !== b.created_at) {
    return a.created_at < b.created_at ? -1 : 1;
  }

  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

export class WorkspaceList {
  readonly entries: Map<string, WorkspaceEntry>;
  readonly folders: Map<string, WorkspaceFolder>;
  readonly activeId: string | null;

  constructor(
    entries: Map<string, WorkspaceEntry>,
    folders: Map<string, WorkspaceFolder> = new Map(),
    activeId: string | null = null,
  ) {
    this.entries = entries;
    this.folders = folders;
    this.activeId = activeId;
  }

  static fromState(
    items: WorkspaceEntry[],
    folderItems: WorkspaceFolder[],
    previousActiveId: string | null = null,
    autoSelectFirst = false,
  ): WorkspaceList {
    const entries = new Map<string, WorkspaceEntry>();

    for (const entry of items) {
      entries.set(entry.plugin.instance_id, entry);
    }

    const folders = new Map<string, WorkspaceFolder>();

    for (const folder of folderItems) {
      folders.set(folder.id, folder);
    }

    let activeId = previousActiveId && entries.has(previousActiveId) ? previousActiveId : null;

    if (activeId === null && autoSelectFirst && entries.size > 0) {
      const sorted = Array.from(entries.values()).sort(compareEntries);
      activeId = sorted[0]?.plugin.instance_id ?? null;
    }

    return new WorkspaceList(entries, folders, activeId);
  }

  isEmpty(): boolean {
    return this.entries.size === 0 && this.folders.size === 0;
  }

  active(): WorkspaceEntry | null {
    return this.activeId ? (this.entries.get(this.activeId) ?? null) : null;
  }

  select(instanceId: string | null): WorkspaceList {
    return new WorkspaceList(this.entries, this.folders, instanceId);
  }

  upsert(entry: WorkspaceEntry): WorkspaceList {
    const entries = new Map(this.entries);
    entries.set(entry.plugin.instance_id, entry);

    return new WorkspaceList(entries, this.folders, this.activeId ?? entry.plugin.instance_id);
  }

  remove(instanceId: string): WorkspaceList {
    if (!this.entries.has(instanceId) && this.activeId !== instanceId) {
      return this;
    }

    const entries = new Map(this.entries);
    entries.delete(instanceId);

    let activeId = this.activeId === instanceId ? null : this.activeId;

    if (activeId === null && entries.size > 0) {
      const sorted = Array.from(entries.values()).sort(compareEntries);
      activeId = sorted[0]?.plugin.instance_id ?? null;
    }

    return new WorkspaceList(entries, this.folders, activeId);
  }

  upsertFolder(folder: WorkspaceFolder): WorkspaceList {
    const folders = new Map(this.folders);
    folders.set(folder.id, folder);

    return new WorkspaceList(this.entries, folders, this.activeId);
  }

  removeFolder(id: string): WorkspaceList {
    if (!this.folders.has(id)) {
      return this;
    }

    const folders = new Map(this.folders);
    folders.delete(id);

    return new WorkspaceList(this.entries, folders, this.activeId);
  }

  applyEvent(event: ServiceEvent<WorkspaceService>): WorkspaceList {
    switch (event.name) {
      case "workspace.entry_created":
        return this.upsert(event.payload);
      case "workspace.entry_deleted":
        return this.remove(event.payload.plugin.instance_id);
      case "workspace.folder_created":
        return this.upsertFolder(event.payload);
      case "workspace.folder_deleted":
        return this.removeFolder(event.payload.id);
    }
  }

  ordered(): WorkspaceEntry[] {
    return Array.from(this.entries.values()).sort(compareEntries);
  }

  orderedFolders(): WorkspaceFolder[] {
    return Array.from(this.folders.values()).sort(compareFolders);
  }
}

export function formatError(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}
