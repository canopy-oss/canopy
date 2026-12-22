import type { ServiceEvent } from "@canopy/plugin-sdk/client";
import type WorkspaceService from "./service";
import type { WorkspaceEntry } from "./service";

export class WorkspaceList {
  readonly entries: Map<string, WorkspaceEntry>;
  readonly activeId: string | null;

  constructor(entries: Map<string, WorkspaceEntry>, activeId: string | null = null) {
    this.entries = entries;
    this.activeId = activeId;
  }

  static fromEntries(
    items: WorkspaceEntry[],
    previousActiveId: string | null = null,
  ): WorkspaceList {
    const entries = new Map<string, WorkspaceEntry>();

    for (const entry of items) {
      entries.set(entry.plugin.instance_id, entry);
    }

    const activeId =
      previousActiveId && entries.has(previousActiveId) ? previousActiveId : null;

    return new WorkspaceList(entries, activeId);
  }

  isEmpty(): boolean {
    return this.entries.size === 0;
  }

  active(): WorkspaceEntry | null {
    return this.activeId ? (this.entries.get(this.activeId) ?? null) : null;
  }

  select(instanceId: string | null): WorkspaceList {
    return new WorkspaceList(this.entries, instanceId);
  }

  upsert(entry: WorkspaceEntry): WorkspaceList {
    const entries = new Map(this.entries);
    entries.set(entry.plugin.instance_id, entry);

    return new WorkspaceList(entries, this.activeId);
  }

  remove(instanceId: string): WorkspaceList {
    if (!this.entries.has(instanceId) && this.activeId !== instanceId) {
      return this;
    }

    const entries = new Map(this.entries);
    entries.delete(instanceId);
    const activeId = this.activeId === instanceId ? null : this.activeId;

    return new WorkspaceList(entries, activeId);
  }

  applyEvent(event: ServiceEvent<WorkspaceService>): WorkspaceList {
    switch (event.name) {
      case "workspace.entry_created":
        return this.upsert(event.payload);
      case "workspace.entry_deleted":
        return this.remove(event.payload.plugin.instance_id);
    }
  }

  ordered(): WorkspaceEntry[] {
    const list = Array.from(this.entries.values());

    list.sort((a, b) => {
      if (a.created_at !== b.created_at) {
        return a.created_at < b.created_at ? -1 : 1;
      }

      return a.plugin.instance_id < b.plugin.instance_id
        ? -1
        : a.plugin.instance_id > b.plugin.instance_id
          ? 1
          : 0;
    });

    return list;
  }
}

export function formatError(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function shortPluginTag(name: string): string {
  const parts = name.split("/");

  return parts[parts.length - 1] ?? name;
}
