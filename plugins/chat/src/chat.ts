import type { UserProfile } from "@canopy-oss/plugin-sdk/client";
import type { AgentStatus, ChatMessage, MessagePage } from "./service";

const GROUP_WINDOW_MS = 5 * 60 * 1000;

export class MessageStore {
  readonly items: Map<string, ChatMessage>;
  readonly nextCursor: string | null;

  constructor(items: Map<string, ChatMessage>, nextCursor: string | null = null) {
    this.items = items;
    this.nextCursor = nextCursor;
  }

  static fromPage(page: MessagePage): MessageStore {
    const items = new Map<string, ChatMessage>();

    for (const msg of page.messages) {
      items.set(msg.id, msg);
    }

    return new MessageStore(items, page.next_cursor);
  }

  isEmpty(): boolean {
    return this.items.size === 0;
  }

  get(id: string): ChatMessage | null {
    return this.items.get(id) ?? null;
  }

  upsert(message: ChatMessage): MessageStore {
    const existing = this.items.get(message.id);

    if (existing && message.revision < existing.revision) {
      return this;
    }

    const next = new Map(this.items);
    next.set(message.id, message);

    return new MessageStore(next, this.nextCursor);
  }

  remove(id: string): MessageStore {
    if (!this.items.has(id)) {
      return this;
    }

    const next = new Map(this.items);
    next.delete(id);

    return new MessageStore(next, this.nextCursor);
  }

  prependPage(page: MessagePage): MessageStore {
    const next = new Map(this.items);

    for (const msg of page.messages) {
      const existing = next.get(msg.id);

      if (!existing || msg.revision >= existing.revision) {
        next.set(msg.id, msg);
      }
    }

    return new MessageStore(next, page.next_cursor);
  }

  ordered(): ChatMessage[] {
    const list = Array.from(this.items.values());

    list.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));

    return list;
  }
}

export class AgentStatusStore {
  readonly statuses: Map<string, AgentStatus>;

  constructor(statuses: Map<string, AgentStatus> = new Map()) {
    this.statuses = statuses;
  }

  static fromList(list: AgentStatus[]): AgentStatusStore {
    const map = new Map<string, AgentStatus>();

    for (const status of list) {
      map.set(`${status.thread_id}:${status.agent_id}`, status);
    }

    return new AgentStatusStore(map);
  }

  upsert(status: AgentStatus): AgentStatusStore {
    const key = `${status.thread_id}:${status.agent_id}`;
    const existing = this.statuses.get(key);

    if (existing && status.revision < existing.revision) {
      return this;
    }

    const next = new Map(this.statuses);
    next.set(key, status);

    return new AgentStatusStore(next);
  }

  activeForThread(threadId: string): AgentStatus[] {
    const result: AgentStatus[] = [];

    for (const status of this.statuses.values()) {
      if (status.thread_id !== threadId) {
        continue;
      }

      if (status.state === "done" && status.summary.length === 0) {
        continue;
      }

      result.push(status);
    }

    result.sort((a, b) => (a.agent_id < b.agent_id ? -1 : a.agent_id > b.agent_id ? 1 : 0));

    return result;
  }
}

export type TimelineRow =
  | { kind: "date"; key: string; label: string }
  | { kind: "message"; key: string; message: ChatMessage; grouped: boolean };

function dayKey(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

export function formatDateDivider(iso: string): string {
  const date = new Date(iso);

  if (Number.isNaN(date.getTime())) {
    return "";
  }

  const now = new Date();
  const todayKey = dayKey(now);
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  const targetKey = dayKey(date);

  if (targetKey === todayKey) {
    return "Today";
  }

  if (targetKey === dayKey(yesterday)) {
    return "Yesterday";
  }

  const sameYear = date.getFullYear() === now.getFullYear();

  return date.toLocaleDateString(undefined, {
    weekday: "short",
    month: "short",
    day: "numeric",
    ...(sameYear ? {} : { year: "numeric" }),
  });
}

export function formatTime(iso: string): string {
  const date = new Date(iso);

  if (Number.isNaN(date.getTime())) {
    return "";
  }

  return date.toLocaleTimeString(undefined, {
    hour: "numeric",
    minute: "2-digit",
  });
}

export function formatRelativeTime(iso: string): string {
  const date = new Date(iso);

  if (Number.isNaN(date.getTime())) {
    return "";
  }

  const diffMs = Date.now() - date.getTime();

  if (diffMs < 60_000) {
    return "just now";
  }

  if (diffMs < 3_600_000) {
    return `${Math.floor(diffMs / 60_000)}m ago`;
  }

  if (diffMs < 86_400_000) {
    return `${Math.floor(diffMs / 3_600_000)}h ago`;
  }

  return formatDateDivider(iso);
}

export function buildTimelineRows(messages: readonly ChatMessage[]): TimelineRow[] {
  const rows: TimelineRow[] = [];
  let lastDay: string | null = null;
  let prevMessage: ChatMessage | null = null;

  for (const message of messages) {
    const date = new Date(message.created_at);
    const currentDay = Number.isNaN(date.getTime()) ? "unknown" : dayKey(date);

    if (currentDay !== lastDay) {
      rows.push({
        kind: "date",
        key: `date:${currentDay}`,
        label: formatDateDivider(message.created_at),
      });

      lastDay = currentDay;
      prevMessage = null;
    }

    let grouped = false;

    if (prevMessage !== null && prevMessage.author_id === message.author_id) {
      const prevTime = new Date(prevMessage.created_at).getTime();
      const currTime = date.getTime();
      const prevHasThreadBar =
        prevMessage.reply_count > 0 || prevMessage.subscribed_agent_ids.length > 0;
      const prevIsPlugin = prevMessage.content.type !== "text";

      if (
        !prevHasThreadBar &&
        !prevIsPlugin &&
        Number.isFinite(prevTime) &&
        Number.isFinite(currTime) &&
        currTime - prevTime <= GROUP_WINDOW_MS
      ) {
        grouped = true;
      }
    }

    rows.push({
      kind: "message",
      key: `msg:${message.id}`,
      message,
      grouped,
    });

    prevMessage = message;
  }

  return rows;
}

export interface MentionMatch {
  start: number;
  end: number;
  query: string;
}

export interface MentionSelectionResult {
  text: string;
  caret: number;
  token: string;
}

export function findActiveMention(text: string, caret: number): MentionMatch | null {
  const boundedCaret = Math.max(0, Math.min(caret, text.length));
  const before = text.slice(0, boundedCaret);
  const match = /(^|\s)@([^\s@\n]{0,32})$/.exec(before);

  if (!match) {
    return null;
  }

  const leadingLen = match[1].length;
  const start = match.index + leadingLen;

  return {
    start,
    end: boundedCaret,
    query: match[2],
  };
}

export function formatMentionToken(user: Pick<UserProfile, "displayName">): string {
  const trimmed = user.displayName.trim();

  if (/\s/.test(trimmed)) {
    return `@[${trimmed}]`;
  }

  return `@${trimmed}`;
}

export function applyMentionSelection(
  text: string,
  caret: number,
  user: Pick<UserProfile, "displayName">,
): MentionSelectionResult {
  const match = findActiveMention(text, caret);
  const token = formatMentionToken(user);

  if (match) {
    const after = text.slice(match.end);
    const spacer = after.startsWith(" ") ? "" : " ";

    return {
      text: `${text.slice(0, match.start)}${token}${spacer}${after}`,
      caret: match.start + token.length + 1,
      token,
    };
  }

  const prefix = text.length > 0 && !/\s$/.test(text) ? " " : "";
  const nextText = `${text}${prefix}${token} `;

  return {
    text: nextText,
    caret: nextText.length,
    token,
  };
}

export function filterMentionCandidates(
  users: readonly UserProfile[],
  query: string,
  currentUserId?: string | null,
): UserProfile[] {
  const needle = query.trim().toLowerCase();

  return users.filter((user) => {
    if (currentUserId && user.id === currentUserId) {
      return false;
    }

    if (!needle) {
      return true;
    }

    return (
      user.displayName.toLowerCase().includes(needle) ||
      (user.email?.toLowerCase().includes(needle) ?? false) ||
      (user.description?.toLowerCase().includes(needle) ?? false)
    );
  });
}

export function collectMentionIds(
  body: string,
  trackedMentions: ReadonlyMap<string, string>,
): string[] {
  const ids = new Set<string>();

  for (const [token, userId] of trackedMentions.entries()) {
    if (body.includes(token)) {
      ids.add(userId);
    }
  }

  return Array.from(ids);
}

export function formatError(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}
