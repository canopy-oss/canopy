import {
  CanopyError,
  CanopyPlugin,
  event,
  param,
  rpc,
  service,
  type StoredObject,
} from "@canopy/plugin-sdk/server";

export interface Todo {
  id: string;
  title: string;
  completed: boolean;
  revision: number;
  created_at: string;
  updated_at: string | null;
}

export class TodoEvents {
  @event("Emitted when a new task is created")
  "todo.created"!: Todo;

  @event("Emitted when a task is completed or reopened")
  "todo.updated"!: Todo;

  @event("Emitted when a task is deleted")
  "todo.deleted"!: Todo;
}

interface StoredValue {
  id: string;
  title: string;
  completed: boolean;
}

const COLLECTION = "tasks";
const MAX_TASKS = 100;

function taskKey(id: string): { collectionKey: string; rangeKey: string } {
  if (id.length === 0 || id.length > 64 || !/^[a-zA-Z0-9-]+$/.test(id)) {
    throw CanopyError.invalidArgument("invalid task id");
  }

  return { collectionKey: COLLECTION, rangeKey: id };
}

function toTodo(obj: StoredObject<StoredValue>): Todo {
  return {
    id: obj.value.id,
    title: obj.value.title,
    completed: obj.value.completed,
    revision: obj.revision,
    created_at: obj.createdAt,
    updated_at: obj.updatedAt,
  };
}

@service("Task list plugin backed by Canopy tenant object storage", {
  events: TodoEvents,
})
export default class TodoService extends CanopyPlugin<{ events: TodoEvents }> {
  @rpc("Create a new task")
  async create(@param("Task title") title: string): Promise<Todo> {
    const trimmed = title.trim();

    if (trimmed.length === 0 || trimmed.length > 200) {
      throw CanopyError.invalidArgument("invalid task title");
    }

    const id = crypto.randomUUID();
    const key = taskKey(id);

    const stored = await this.runtime.putObject<StoredValue>({
      key,
      value: { id, title: trimmed, completed: false },
    });

    const todo = toTodo(stored);
    this.emitEvent("todo.created", todo);

    return todo;
  }

  @rpc("Get a task by ID")
  async get(@param("Task ID") id: string): Promise<Todo | null> {
    const stored = await this.runtime.getObject<StoredValue>(taskKey(id));

    return stored ? toTodo(stored) : null;
  }

  @rpc("List tasks")
  async list(): Promise<Todo[]> {
    const page = await this.runtime.queryObjects<StoredValue>({
      collectionKey: COLLECTION,
      limit: MAX_TASKS,
      direction: "asc",
    });

    return page.objects.map(toTodo);
  }

  @rpc("Mark a task completed or open")
  async complete(
    @param("Task ID") id: string,
    @param("Whether the task is completed") completed: boolean,
  ): Promise<Todo> {
    const key = taskKey(id);
    const existing = await this.runtime.getObject<StoredValue>(key);

    if (existing === null) {
      throw CanopyError.notFound("task not found");
    }

    const stored = await this.runtime.putObject<StoredValue>({
      key,
      value: { ...existing.value, completed },
    });

    const todo = toTodo(stored);
    this.emitEvent("todo.updated", todo);

    return todo;
  }

  @rpc("Delete a task by ID")
  async delete(@param("Task ID") id: string): Promise<Todo | null> {
    const deleted = await this.runtime.deleteObject<StoredValue>(taskKey(id));

    if (!deleted) {
      return null;
    }

    const todo = toTodo(deleted);
    this.emitEvent("todo.deleted", todo);

    return todo;
  }

  @rpc("Start an agent session for this todo list")
  async trigger_agent(
    @param("Agent user ID") agent_id: string,
    @param("Prompt for the agent") prompt: string,
  ): Promise<string> {
    if (!agent_id.trim()) {
      throw CanopyError.invalidArgument("Invalid agent ID");
    }

    return this.runtime.createAgentSession({
      agentId: agent_id,
      prompt,
      context: {
        plugin_instance_id: this.instanceId,
      },
      subscriptions: [
        {
          eventName: "todo.updated",
        },
      ],
    });
  }
}
