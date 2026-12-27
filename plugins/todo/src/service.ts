import {
  CanopyError,
  CanopyPlugin,
  event,
  param,
  rpc,
  service,
  type StoredObject,
  type UserPage,
} from "@canopy-oss/plugin-sdk/server";

export interface Todo {
  id: string;
  title: string;
  description: string | null;
  completed: boolean;
  created_by: string;
  assignee_id: string | null;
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
  description?: string | null;
  completed: boolean;
  created_by?: string;
  assignee_id?: string | null;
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
    description: obj.value.description ?? null,
    completed: obj.value.completed,
    created_by: obj.value.created_by ?? "",
    assignee_id: obj.value.assignee_id ?? null,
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
  async create(
    @param("Task title") title: string,
    @param("Optional detailed description", { optional: true }) description?: string,
  ): Promise<Todo> {
    const trimmed = title.trim();

    if (trimmed.length === 0 || trimmed.length > 200) {
      throw CanopyError.invalidArgument("invalid task title");
    }

    const trimmedDesc = typeof description === "string" ? description.trim() : "";

    if (trimmedDesc.length > 4_000) {
      throw CanopyError.invalidArgument("task description is too long");
    }

    const id = crypto.randomUUID();
    const key = taskKey(id);

    const stored = await this.runtime.putObject<StoredValue>({
      key,
      value: {
        id,
        title: trimmed,
        description: trimmedDesc.length > 0 ? trimmedDesc : null,
        completed: false,
        created_by: this.userId,
        assignee_id: null,
      },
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

  @rpc("Assign or unassign a task")
  async assign(
    @param("Task ID") id: string,
    @param("Assignee user ID, or empty string to unassign") assignee_id: string,
  ): Promise<Todo> {
    const key = taskKey(id);
    const existing = await this.runtime.getObject<StoredValue>(key);

    if (existing === null) {
      throw CanopyError.notFound("task not found");
    }

    const trimmed = assignee_id.trim();
    let nextAssignee: string | null = null;
    let assignedAgent: { id: string; displayName: string } | null = null;

    if (trimmed.length > 0) {
      const user = await this.runtime.getUser(trimmed);

      if (user === null) {
        throw CanopyError.notFound("assignee user not found");
      }

      nextAssignee = user.id;

      if (user.kind === "agent") {
        assignedAgent = { id: user.id, displayName: user.displayName };
      }
    }

    const stored = await this.runtime.putObject<StoredValue>({
      key,
      value: { ...existing.value, assignee_id: nextAssignee },
    });

    const todo = toTodo(stored);
    this.emitEvent("todo.updated", todo);

    if (assignedAgent !== null) {
      await this.runtime.createAgentSession({
        agentId: assignedAgent.id,
        prompt: [
          `You (${assignedAgent.displayName}) were assigned a todo in plugin instance ${this.instanceId}:`,
          `- Todo ID: ${todo.id}`,
          `- Title: ${todo.title}`,
          ...(todo.description ? [`- Description: ${todo.description}`] : []),
          ``,
          `Use your Canopy MCP tools on plugin instance ${this.instanceId} (e.g. list_assignees, create, assign, complete) to fulfill this todo.`,
        ].join("\n"),
        context: {
          plugin_instance_id: this.instanceId,
          todo_id: todo.id,
          todo_title: todo.title,
        },
        subscriptions: [
          {
            eventName: "todo.updated",
            filter: {
              assignee_id: assignedAgent.id,
            },
          },
        ],
      });
    }

    return todo;
  }

  @rpc("List users eligible for assignment in this todo instance")
  async list_assignees(
    @param("Optional search query", { optional: true }) query?: string,
  ): Promise<UserPage> {
    return this.runtime.listUsers(query ? { query } : {});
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
