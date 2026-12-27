import type { ServiceEvent } from "@canopy-oss/plugin-sdk/client";
import type TodoService from "./service";
import type { Todo } from "./service";

export class TodoList {
  readonly items: Map<string, Todo>;
  readonly selectedId: string | null;

  constructor(items: Map<string, Todo>, selectedId: string | null = null) {
    this.items = items;
    this.selectedId = selectedId;
  }

  static fromItems(items: Todo[]): TodoList {
    const map = new Map<string, Todo>();

    for (const todo of items) {
      map.set(todo.id, todo);
    }

    return new TodoList(map);
  }

  isEmpty(): boolean {
    return this.items.size === 0;
  }

  selected(): Todo | null {
    return this.selectedId ? (this.items.get(this.selectedId) ?? null) : null;
  }

  select(todo: Todo | null): TodoList {
    if (!todo) {
      return new TodoList(this.items, null);
    }

    const updated = this.upsert(todo);

    return new TodoList(updated.items, todo.id);
  }

  upsert(todo: Todo): TodoList {
    const existing = this.items.get(todo.id);

    if (existing && todo.revision < existing.revision) {
      return this;
    }

    const items = new Map(this.items);
    items.set(todo.id, todo);

    return new TodoList(items, this.selectedId);
  }

  remove(id: string): TodoList {
    if (!this.items.has(id) && this.selectedId !== id) {
      return this;
    }

    const items = new Map(this.items);
    items.delete(id);
    const selectedId = this.selectedId === id ? null : this.selectedId;

    return new TodoList(items, selectedId);
  }

  applyEvent(event: ServiceEvent<TodoService>): TodoList {
    switch (event.name) {
      case "todo.created":
      case "todo.updated":
        return this.upsert(event.payload);
      case "todo.deleted":
        return this.remove(event.payload.id);
    }
  }

  ordered(): Todo[] {
    const list = Array.from(this.items.values());

    list.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));

    return list;
  }
}

export function formatError(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function isNotFoundError(err: unknown): boolean {
  return formatError(err).toLowerCase().includes("not found");
}
