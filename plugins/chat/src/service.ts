import {
  CanopyError,
  CanopyPlugin,
  event,
  field,
  optional,
  param,
  rpc,
  service,
  type JsonSchema,
  type PluginInstanceRecord,
  type StoredObject,
  type UserKind,
} from "@canopy/plugin-sdk/server";

export type AgentStatusState = "thinking" | "working" | "done" | "error";

export interface ChatMessage {
  id: string;
  thread_id: string | null;
  author_id: string;
  author_kind: UserKind;
  body: string;
  mention_ids: string[];
  reactions: Record<string, string[]>;
  edited_at: string | null;
  reply_count: number;
  last_reply_at: string | null;
  reply_author_ids: string[];
  subscribed_agent_ids: string[];
  revision: number;
  created_at: string;
  updated_at: string | null;
}

export interface MessagePage {
  messages: ChatMessage[];
  next_cursor: string | null;
}

export interface AgentStatus {
  thread_id: string;
  agent_id: string;
  state: AgentStatusState;
  summary: string;
  detail: string | null;
  updated_at: string;
  revision: number;
}

export interface ThreadAgentPromptEvent {
  thread_id: string;
  agent_id: string;
  reply_id: string;
  author_id: string;
  author_name: string;
  author_kind: UserKind;
  body: string;
}

export class AllowedTabPlugin {
  @field("Plugin identifier (namespace/name)")
  name!: string;

  @field("Plugin version")
  version!: string;

  @optional("Human-readable label")
  label?: string;

  @optional("nsh-longbridge icon name for this tab")
  icon?: string;

  @optional("Default configuration passed when creating this child tab plugin")
  config?: Record<string, unknown>;
}

export class ChatConfig {
  @optional("Plugin types allowed as extra tabs inside this chat channel", {
    items: AllowedTabPlugin,
  })
  tab_plugins?: AllowedTabPlugin[];
}

export interface AllowedTabDescriptor {
  name: string;
  version: string;
  label?: string;
  icon?: string;
  config?: Record<string, unknown>;
  description?: string | null;
  config_schema?: JsonSchema | null;
}

export interface ChatTab {
  name: string;
  icon?: string;
  plugin: {
    instance_id: string;
    name: string;
    version: string;
  };
  created_at: string;
}

export class ChatEvents {
  @event("Emitted when a top-level chat message is posted")
  "chat.message_created"!: ChatMessage;

  @event("Emitted when a top-level chat message is edited, reacted to, or updated with thread metadata")
  "chat.message_updated"!: ChatMessage;

  @event("Emitted when a top-level chat message is deleted")
  "chat.message_deleted"!: ChatMessage;

  @event("Emitted when a reply is posted in a thread")
  "chat.reply_created"!: ChatMessage;

  @event("Emitted when a thread reply is edited or reacted to")
  "chat.reply_updated"!: ChatMessage;

  @event("Emitted when a thread reply is deleted")
  "chat.reply_deleted"!: ChatMessage;

  @event("Emitted to wake an already-subscribed agent on a new human reply in a thread")
  "chat.thread_agent_prompt"!: ThreadAgentPromptEvent;

  @event("Emitted when an agent updates its progress status on a thread")
  "chat.agent_status_updated"!: AgentStatus;

  @event("Emitted when a child plugin tab is added to this chat channel")
  "chat.tab_created"!: ChatTab;

  @event("Emitted when a child plugin tab is removed from this chat channel")
  "chat.tab_deleted"!: ChatTab;
}

interface StoredMessage {
  id: string;
  thread_id: string | null;
  author_id: string;
  author_kind: UserKind;
  body: string;
  mention_ids: string[];
  reactions: Record<string, string[]>;
  edited_at: string | null;
  reply_count: number;
  last_reply_at: string | null;
  reply_author_ids: string[];
  subscribed_agent_ids: string[];
}

interface StoredAgentStatus {
  thread_id: string;
  agent_id: string;
  state: AgentStatusState;
  summary: string;
  detail: string | null;
  updated_at: string;
}

const MESSAGES_COLLECTION = "messages";
const AGENT_STATUS_COLLECTION = "agent_status";
const DEFAULT_PAGE_LIMIT = 50;
const MAX_PAGE_LIMIT = 100;
const MAX_BODY_LENGTH = 16_000;
const MAX_STATUS_SUMMARY_LENGTH = 240;
const MAX_STATUS_DETAIL_LENGTH = 2_000;
const MAX_EMOJI_LENGTH = 32;
const MAX_REPLY_AUTHORS = 6;
const VALID_STATUS_STATES: ReadonlySet<string> = new Set(["thinking", "working", "done", "error"]);

function newSortableId(): string {
  const ts = String(Date.now()).padStart(16, "0");

  return `${ts}-${crypto.randomUUID()}`;
}

function validateId(id: string, label: string): string {
  if (typeof id !== "string" || id.length === 0 || id.length > 80 || !/^[a-zA-Z0-9_-]+$/.test(id)) {
    throw CanopyError.invalidArgument(`invalid ${label}`);
  }

  return id;
}

function validateBody(body: string): string {
  if (typeof body !== "string") {
    throw CanopyError.invalidArgument("message body must be a string");
  }

  const trimmed = body.trim();

  if (trimmed.length === 0) {
    throw CanopyError.invalidArgument("message body cannot be empty");
  }

  if (trimmed.length > MAX_BODY_LENGTH) {
    throw CanopyError.invalidArgument(`message body exceeds ${MAX_BODY_LENGTH} characters`);
  }

  return trimmed;
}

function normalizeLimit(limit?: number): number {
  if (limit === undefined || limit === null) {
    return DEFAULT_PAGE_LIMIT;
  }

  const n = Math.floor(limit);

  if (!Number.isFinite(n) || n < 1) {
    throw CanopyError.invalidArgument("limit must be at least 1");
  }

  return Math.min(n, MAX_PAGE_LIMIT);
}

function threadCollection(threadId: string): string {
  return `thread:${validateId(threadId, "thread id")}`;
}

function messageKey(id: string, threadId?: string | null): { collectionKey: string; rangeKey: string } {
  const validId = validateId(id, "message id");

  if (threadId) {
    return { collectionKey: threadCollection(threadId), rangeKey: validId };
  }

  return { collectionKey: MESSAGES_COLLECTION, rangeKey: validId };
}

function agentStatusKey(threadId: string, agentId: string): { collectionKey: string; rangeKey: string } {
  return {
    collectionKey: AGENT_STATUS_COLLECTION,
    rangeKey: `${validateId(threadId, "thread id")}:${agentId}`,
  };
}

function toMessage(obj: StoredObject<StoredMessage>): ChatMessage {
  return {
    id: obj.value.id,
    thread_id: obj.value.thread_id ?? null,
    author_id: obj.value.author_id,
    author_kind: obj.value.author_kind ?? "human",
    body: obj.value.body,
    mention_ids: Array.isArray(obj.value.mention_ids) ? obj.value.mention_ids : [],
    reactions: obj.value.reactions ?? {},
    edited_at: obj.value.edited_at ?? null,
    reply_count: obj.value.reply_count ?? 0,
    last_reply_at: obj.value.last_reply_at ?? null,
    reply_author_ids: Array.isArray(obj.value.reply_author_ids) ? obj.value.reply_author_ids : [],
    subscribed_agent_ids: Array.isArray(obj.value.subscribed_agent_ids)
      ? obj.value.subscribed_agent_ids
      : [],
    revision: obj.revision,
    created_at: obj.createdAt,
    updated_at: obj.updatedAt,
  };
}

function toAgentStatus(obj: StoredObject<StoredAgentStatus>): AgentStatus {
  return {
    thread_id: obj.value.thread_id,
    agent_id: obj.value.agent_id,
    state: obj.value.state,
    summary: obj.value.summary,
    detail: obj.value.detail ?? null,
    updated_at: obj.value.updated_at ?? obj.updatedAt ?? obj.createdAt,
    revision: obj.revision,
  };
}

function toTab(instance: PluginInstanceRecord): ChatTab {
  const title =
    typeof instance.metadata?.title === "string" && instance.metadata.title.length > 0
      ? instance.metadata.title
      : instance.plugin.name;
  const icon =
    typeof instance.metadata?.icon === "string" && instance.metadata.icon.length > 0
      ? instance.metadata.icon
      : undefined;

  return {
    name: title,
    ...(icon ? { icon } : {}),
    plugin: {
      instance_id: instance.id,
      name: instance.plugin.name,
      version: instance.plugin.version,
    },
    created_at: instance.createdAt,
  };
}

@service("Channel chat plugin with Markdown, threads, reactions, @mention agent sessions, and child tabs", {
  config: ChatConfig,
  events: ChatEvents,
})
export default class ChatService extends CanopyPlugin<{
  config: ChatConfig;
  events: ChatEvents;
}> {
  @rpc("List plugin types allowed as tabs inside this chat channel with their config schemas")
  async allowed_tab_plugins(): Promise<AllowedTabDescriptor[]> {
    const allowed = Array.isArray(this.config?.tab_plugins) ? this.config.tab_plugins : [];

    return Promise.all(
      allowed.map(async (plugin) => {
        let manifest = null;

        try {
          manifest = await this.runtime.describePlugin(plugin.name, plugin.version);
        } catch {
          manifest = null;
        }

        return {
          name: plugin.name,
          version: plugin.version,
          ...(plugin.label ? { label: plugin.label } : {}),
          ...(plugin.icon ? { icon: plugin.icon } : {}),
          ...(plugin.config ? { config: plugin.config } : {}),
          description: manifest?.description ?? null,
          config_schema: manifest?.config_schema ?? null,
        };
      }),
    );
  }

  @rpc("List child plugin tabs mounted in this chat channel")
  async list_tabs(): Promise<ChatTab[]> {
    const page = await this.runtime.listChildren({ limit: 50 });

    return page.children.map(toTab);
  }

  @rpc("Add a new child plugin tab to this chat channel")
  async create_tab(
    @param("Display title for the tab") name: string,
    @param("Plugin name") plugin_name: string,
    @param("Plugin version") plugin_version: string,
    @param("Optional template label when multiple templates share a plugin identity", {
      optional: true,
    })
    template_label?: string,
    @param("Optional user-supplied configuration fields for the child tab plugin", { optional: true })
    user_config?: Record<string, unknown>,
  ): Promise<ChatTab> {
    const trimmed = name.trim();

    if (trimmed.length === 0 || trimmed.length > 100) {
      throw CanopyError.invalidArgument("invalid tab name");
    }

    const allowed = Array.isArray(this.config?.tab_plugins) ? this.config.tab_plugins : [];
    const matched =
      allowed.find(
        (plugin) =>
          plugin.name === plugin_name &&
          plugin.version === plugin_version &&
          (template_label === undefined || plugin.label === template_label),
      ) ??
      allowed.find(
        (plugin) => plugin.name === plugin_name && plugin.version === plugin_version,
      );

    if (!matched) {
      throw CanopyError.permissionDenied("plugin is not allowed as a tab in this chat");
    }

    const mergedConfig: Record<string, unknown> = {
      ...(user_config ?? {}),
      ...(matched.config ?? {}),
    };

    const created = await this.runtime.createInstance({
      plugin: { name: plugin_name, version: plugin_version },
      config: mergedConfig,
      metadata: {
        title: trimmed,
        ...(matched.icon ? { icon: matched.icon } : {}),
      },
    });

    const tab = toTab(created);
    this.emitEvent("chat.tab_created", tab);

    return tab;
  }

  @rpc("Remove a child plugin tab from this chat channel")
  async delete_tab(@param("Child plugin instance ID") instance_id: string): Promise<ChatTab | null> {
    if (!instance_id) {
      throw CanopyError.invalidArgument("invalid tab id");
    }

    const deleted = await this.runtime.deleteChildInstance(instance_id);

    if (!deleted) {
      return null;
    }

    const tab = toTab(deleted);
    this.emitEvent("chat.tab_deleted", tab);

    return tab;
  }
  @rpc("List top-level messages in chronological order, with cursor pagination for older history")
  async list_messages(
    @param("Maximum number of messages to return (1-100)", {
      optional: true,
      integer: true,
      minimum: 1,
      maximum: MAX_PAGE_LIMIT,
    })
    limit?: number,
    @param("Cursor returned as next_cursor from a previous page to load older messages", {
      optional: true,
    })
    before?: string,
  ): Promise<MessagePage> {
    const page = await this.runtime.queryObjects<StoredMessage>({
      collectionKey: MESSAGES_COLLECTION,
      limit: normalizeLimit(limit),
      direction: "desc",
      after: before ? { rangeKey: validateId(before, "cursor") } : undefined,
    });

    return {
      messages: page.objects.map(toMessage).reverse(),
      next_cursor: page.next?.rangeKey ?? null,
    };
  }

  @rpc("Get a single message or thread reply by ID")
  async get_message(
    @param("Message ID") id: string,
    @param("Parent thread ID if fetching a reply", { optional: true }) thread_id?: string,
  ): Promise<ChatMessage | null> {
    const stored = await this.runtime.getObject<StoredMessage>(messageKey(id, thread_id));

    return stored ? toMessage(stored) : null;
  }

  @rpc("Post a new top-level message; @mentioning an agent starts a thread and subscribes the agent to human replies")
  async send_message(
    @param("Markdown message body") body: string,
    @param("Optional list of mentioned user IDs", { optional: true, items: String })
    mention_ids?: string[],
  ): Promise<ChatMessage> {
    const trimmed = validateBody(body);
    const author = await this.runtime.getUser(this.userId);
    const authorKind: UserKind = author?.kind ?? "human";
    const authorName = author?.displayName ?? this.userId;

    const rawMentionIds = Array.isArray(mention_ids)
      ? Array.from(new Set(mention_ids.filter((id) => typeof id === "string" && id.trim().length > 0)))
      : [];

    const mentionedUsers = rawMentionIds.length > 0 ? await this.runtime.getUsers(rawMentionIds) : [];
    const validMentionIds = mentionedUsers.map((user) => user.id);

    const mentionedAgents = mentionedUsers.filter(
      (user) => user.kind === "agent" && user.status === "active" && user.id !== this.userId,
    );

    const id = newSortableId();

    const stored = await this.runtime.putObject<StoredMessage>({
      key: messageKey(id),
      value: {
        id,
        thread_id: null,
        author_id: this.userId,
        author_kind: authorKind,
        body: trimmed,
        mention_ids: validMentionIds,
        reactions: {},
        edited_at: null,
        reply_count: 0,
        last_reply_at: null,
        reply_author_ids: [],
        subscribed_agent_ids: mentionedAgents.map((agent) => agent.id),
      },
    });

    const message = toMessage(stored);
    this.emitEvent("chat.message_created", message);

    for (const agent of mentionedAgents) {
      await this.startThreadAgentSession(message.id, agent.id, agent.displayName, authorName, trimmed);
    }

    return message;
  }

  @rpc("List replies in a thread in chronological order, with cursor pagination for older replies")
  async list_thread(
    @param("Parent message / thread ID") thread_id: string,
    @param("Maximum number of replies to return (1-100)", {
      optional: true,
      integer: true,
      minimum: 1,
      maximum: MAX_PAGE_LIMIT,
    })
    limit?: number,
    @param("Cursor returned as next_cursor from a previous page to load older replies", {
      optional: true,
    })
    before?: string,
  ): Promise<MessagePage> {
    const page = await this.runtime.queryObjects<StoredMessage>({
      collectionKey: threadCollection(thread_id),
      limit: normalizeLimit(limit),
      direction: "desc",
      after: before ? { rangeKey: validateId(before, "cursor") } : undefined,
    });

    return {
      messages: page.objects.map(toMessage).reverse(),
      next_cursor: page.next?.rangeKey ?? null,
    };
  }

  @rpc("Post a reply in an existing thread; @mentioning a new agent subscribes it to this thread without creating a nested thread")
  async reply(
    @param("Parent message / thread ID") thread_id: string,
    @param("Markdown reply body") body: string,
    @param("Optional list of mentioned user IDs", { optional: true, items: String })
    mention_ids?: string[],
  ): Promise<ChatMessage> {
    const validThreadId = validateId(thread_id, "thread id");
    const trimmed = validateBody(body);

    const parent = await this.runtime.getObject<StoredMessage>(messageKey(validThreadId));

    if (parent === null) {
      throw CanopyError.notFound("thread parent message not found");
    }

    const author = await this.runtime.getUser(this.userId);
    const authorKind: UserKind = author?.kind ?? "human";
    const authorName = author?.displayName ?? this.userId;

    const rawMentionIds = Array.isArray(mention_ids)
      ? Array.from(new Set(mention_ids.filter((id) => typeof id === "string" && id.trim().length > 0)))
      : [];

    const mentionedUsers = rawMentionIds.length > 0 ? await this.runtime.getUsers(rawMentionIds) : [];
    const validMentionIds = mentionedUsers.map((user) => user.id);

    const existingSubscribed = Array.isArray(parent.value.subscribed_agent_ids)
      ? parent.value.subscribed_agent_ids
      : [];

    const existingSubscribedSet = new Set(existingSubscribed);

    const newlyMentionedAgents = mentionedUsers.filter(
      (user) =>
        user.kind === "agent" &&
        user.status === "active" &&
        user.id !== this.userId &&
        !existingSubscribedSet.has(user.id),
    );

    const nextSubscribedAgentIds =
      newlyMentionedAgents.length > 0
        ? [...existingSubscribed, ...newlyMentionedAgents.map((agent) => agent.id)]
        : existingSubscribed;

    const id = newSortableId();

    const storedReply = await this.runtime.putObject<StoredMessage>({
      key: messageKey(id, validThreadId),
      value: {
        id,
        thread_id: validThreadId,
        author_id: this.userId,
        author_kind: authorKind,
        body: trimmed,
        mention_ids: validMentionIds,
        reactions: {},
        edited_at: null,
        reply_count: 0,
        last_reply_at: null,
        reply_author_ids: [],
        subscribed_agent_ids: [],
      },
    });

    const replyMessage = toMessage(storedReply);

    const nextReplyAuthors = parent.value.reply_author_ids.includes(this.userId)
      ? parent.value.reply_author_ids
      : [...parent.value.reply_author_ids, this.userId].slice(-MAX_REPLY_AUTHORS);

    const updatedParent = await this.runtime.putObject<StoredMessage>({
      key: messageKey(validThreadId),
      value: {
        ...parent.value,
        reply_count: (parent.value.reply_count ?? 0) + 1,
        last_reply_at: replyMessage.created_at,
        reply_author_ids: nextReplyAuthors,
        subscribed_agent_ids: nextSubscribedAgentIds,
      },
    });

    this.emitEvent("chat.message_updated", toMessage(updatedParent));
    this.emitEvent("chat.reply_created", replyMessage);

    for (const agentId of existingSubscribed) {
      if (agentId === this.userId) {
        continue;
      }

      this.emitEvent("chat.thread_agent_prompt", {
        thread_id: validThreadId,
        agent_id: agentId,
        reply_id: replyMessage.id,
        author_id: this.userId,
        author_name: authorName,
        author_kind: authorKind,
        body: trimmed,
      });
    }

    for (const agent of newlyMentionedAgents) {
      await this.startThreadAgentSession(
        validThreadId,
        agent.id,
        agent.displayName,
        authorName,
        trimmed,
        parent.value.body,
      );
    }

    if (authorKind === "agent") {
      await this.writeAgentStatus(validThreadId, this.userId, "done", "", null);
    }

    return replyMessage;
  }

  @rpc("Edit an existing message or thread reply (author only)")
  async edit_message(
    @param("Message ID") id: string,
    @param("Updated Markdown message body") body: string,
    @param("Parent thread ID if editing a reply", { optional: true }) thread_id?: string,
  ): Promise<ChatMessage> {
    const trimmed = validateBody(body);
    const key = messageKey(id, thread_id);
    const existing = await this.runtime.getObject<StoredMessage>(key);

    if (existing === null) {
      throw CanopyError.notFound("message not found");
    }

    if (existing.value.author_id !== this.userId) {
      throw CanopyError.permissionDenied("only the author can edit this message");
    }

    const stored = await this.runtime.putObject<StoredMessage>({
      key,
      value: {
        ...existing.value,
        body: trimmed,
        edited_at: new Date().toISOString(),
      },
    });

    const message = toMessage(stored);
    this.emitEvent(thread_id ? "chat.reply_updated" : "chat.message_updated", message);

    return message;
  }

  @rpc("Delete an existing message or thread reply (author only)")
  async delete_message(
    @param("Message ID") id: string,
    @param("Parent thread ID if deleting a reply", { optional: true }) thread_id?: string,
  ): Promise<ChatMessage | null> {
    const key = messageKey(id, thread_id);
    const existing = await this.runtime.getObject<StoredMessage>(key);

    if (existing === null) {
      return null;
    }

    if (existing.value.author_id !== this.userId) {
      throw CanopyError.permissionDenied("only the author can delete this message");
    }

    const deleted = await this.runtime.deleteObject<StoredMessage>(key);

    if (deleted === null) {
      return null;
    }

    const message = toMessage(deleted);

    if (thread_id) {
      const parent = await this.runtime.getObject<StoredMessage>(messageKey(thread_id));

      if (parent !== null) {
        const updatedParent = await this.runtime.putObject<StoredMessage>({
          key: messageKey(thread_id),
          value: {
            ...parent.value,
            reply_count: Math.max(0, (parent.value.reply_count ?? 0) - 1),
          },
        });

        this.emitEvent("chat.message_updated", toMessage(updatedParent));
      }

      this.emitEvent("chat.reply_deleted", message);
    } else {
      this.emitEvent("chat.message_deleted", message);
    }

    return message;
  }

  @rpc("Add or remove an emoji reaction on a message or thread reply")
  async toggle_reaction(
    @param("Message ID") id: string,
    @param("Emoji string (e.g. 👍)") emoji: string,
    @param("Parent thread ID if reacting to a reply", { optional: true }) thread_id?: string,
  ): Promise<ChatMessage> {
    const trimmedEmoji = typeof emoji === "string" ? emoji.trim() : "";

    if (trimmedEmoji.length === 0 || trimmedEmoji.length > MAX_EMOJI_LENGTH) {
      throw CanopyError.invalidArgument("invalid reaction emoji");
    }

    const key = messageKey(id, thread_id);
    const existing = await this.runtime.getObject<StoredMessage>(key);

    if (existing === null) {
      throw CanopyError.notFound("message not found");
    }

    const nextReactions: Record<string, string[]> = { ...(existing.value.reactions ?? {}) };
    const currentUsers = Array.isArray(nextReactions[trimmedEmoji])
      ? [...nextReactions[trimmedEmoji]]
      : [];

    const existingIdx = currentUsers.indexOf(this.userId);

    if (existingIdx >= 0) {
      currentUsers.splice(existingIdx, 1);

      if (currentUsers.length === 0) {
        delete nextReactions[trimmedEmoji];
      } else {
        nextReactions[trimmedEmoji] = currentUsers;
      }
    } else {
      currentUsers.push(this.userId);
      nextReactions[trimmedEmoji] = currentUsers;
    }

    const stored = await this.runtime.putObject<StoredMessage>({
      key,
      value: {
        ...existing.value,
        reactions: nextReactions,
      },
    });

    const message = toMessage(stored);
    this.emitEvent(thread_id ? "chat.reply_updated" : "chat.message_updated", message);

    return message;
  }

  @rpc("Overwrite the caller's live progress status on a thread (intended for agents)")
  async update_agent_status(
    @param("Thread ID") thread_id: string,
    @param("Short status summary (empty string to clear)") summary: string,
    @param("Status state", { optional: true, enum: ["thinking", "working", "done", "error"] })
    state?: AgentStatusState,
    @param("Optional longer progress detail", { optional: true }) detail?: string,
  ): Promise<AgentStatus> {
    const validThreadId = validateId(thread_id, "thread id");
    const nextState: AgentStatusState = state ?? "working";

    if (!VALID_STATUS_STATES.has(nextState)) {
      throw CanopyError.invalidArgument("invalid agent status state");
    }

    const trimmedSummary = typeof summary === "string" ? summary.trim() : "";

    if (trimmedSummary.length > MAX_STATUS_SUMMARY_LENGTH) {
      throw CanopyError.invalidArgument(
        `status summary exceeds ${MAX_STATUS_SUMMARY_LENGTH} characters`,
      );
    }

    const trimmedDetail =
      typeof detail === "string" && detail.trim().length > 0 ? detail.trim() : null;

    if (trimmedDetail !== null && trimmedDetail.length > MAX_STATUS_DETAIL_LENGTH) {
      throw CanopyError.invalidArgument(
        `status detail exceeds ${MAX_STATUS_DETAIL_LENGTH} characters`,
      );
    }

    return this.writeAgentStatus(validThreadId, this.userId, nextState, trimmedSummary, trimmedDetail);
  }

  @rpc("List live agent progress statuses, optionally scoped to a single thread")
  async list_agent_statuses(
    @param("Optional thread ID filter", { optional: true }) thread_id?: string,
  ): Promise<AgentStatus[]> {
    const range = thread_id
      ? {
          start: `${validateId(thread_id, "thread id")}:`,
          end: `${validateId(thread_id, "thread id")}:\uffff`,
        }
      : undefined;

    const page = await this.runtime.queryObjects<StoredAgentStatus>({
      collectionKey: AGENT_STATUS_COLLECTION,
      range,
      limit: MAX_PAGE_LIMIT,
      direction: "asc",
    });

    return page.objects.map(toAgentStatus);
  }

  private async startThreadAgentSession(
    threadId: string,
    agentId: string,
    agentDisplayName: string,
    authorName: string,
    messageBody: string,
    parentBody?: string,
  ): Promise<void> {
    const lines = [
      `You (${agentDisplayName}) were mentioned in Canopy chat plugin instance ${this.instanceId} by ${authorName}.`,
      `- Thread ID: ${threadId}`,
    ];

    if (parentBody !== undefined) {
      lines.push(`- Thread topic:`, parentBody, `- Mentioned in reply:`, messageBody);
    } else {
      lines.push(`- Message:`, messageBody);
    }

    lines.push(
      ``,
      `Use your Canopy MCP tools on plugin instance ${this.instanceId}:`,
      `- Call \`update_agent_status\` with thread_id="${threadId}" as soon as you pick up a request and as you make progress (each call overwrites the previous status).`,
      `- Call \`list_thread\` with thread_id="${threadId}" if you need full thread context.`,
      `- Call \`reply\` with thread_id="${threadId}" to post your Markdown response in this thread (this automatically clears your status).`,
      ``,
      `Note: You will be prompted on subsequent replies in this thread. If you are engaged in a back-and-forth with another agent, determine when the conversation has reached a conclusion or no further action is needed and stop responding to avoid loops.`,
    );

    await this.runtime.createAgentSession({
      agentId,
      prompt: lines.join("\n"),
      context: {
        plugin_instance_id: this.instanceId,
        thread_id: threadId,
        parent_message_id: threadId,
      },
      subscriptions: [
        {
          eventName: "chat.thread_agent_prompt",
          filter: {
            thread_id: threadId,
            agent_id: agentId,
          },
        },
      ],
    });
  }

  private async writeAgentStatus(
    threadId: string,
    agentId: string,
    state: AgentStatusState,
    summary: string,
    detail: string | null,
  ): Promise<AgentStatus> {
    const stored = await this.runtime.putObject<StoredAgentStatus>({
      key: agentStatusKey(threadId, agentId),
      value: {
        thread_id: threadId,
        agent_id: agentId,
        state,
        summary,
        detail,
        updated_at: new Date().toISOString(),
      },
    });

    const status = toAgentStatus(stored);
    this.emitEvent("chat.agent_status_updated", status);

    return status;
  }
}
