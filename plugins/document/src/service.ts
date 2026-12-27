import {
  CanopyError,
  CanopyPlugin,
  event,
  optional,
  param,
  rpc,
  service,
  type StoredObject,
  type UserKind,
} from "@canopy-oss/plugin-sdk/server";
import { buildLiveOps, type InferLiveSnapshot } from "@canopy-oss/plugin-sdk/live";
import { DocumentSchema, MAIN_DOC_NAME } from "./schema";

export type CommentStatus = "open" | "resolved";
export type AgentStatusState = "thinking" | "working" | "done" | "error";

export interface CommentAnchor {
  quote: string;
  prefix: string;
  suffix: string;
}

export interface DocumentComment {
  id: string;
  comment_id: string | null;
  author_id: string;
  author_kind: UserKind;
  body: string;
  anchor: CommentAnchor | null;
  status: CommentStatus;
  resolved_by: string | null;
  resolved_at: string | null;
  mention_ids: string[];
  edited_at: string | null;
  reply_count: number;
  last_reply_at: string | null;
  reply_author_ids: string[];
  subscribed_agent_ids: string[];
  revision: number;
  created_at: string;
  updated_at: string | null;
}

export interface CommentPage {
  comments: DocumentComment[];
  next_cursor: string | null;
}

export interface AgentStatus {
  comment_id: string;
  agent_id: string;
  state: AgentStatusState;
  summary: string;
  detail: string | null;
  updated_at: string;
  revision: number;
}

export interface CommentAgentPromptEvent {
  comment_id: string;
  agent_id: string;
  reply_id: string;
  author_id: string;
  author_name: string;
  author_kind: UserKind;
  body: string;
  quote: string;
}

export class DocumentConfig {
  @optional("Initial document title")
  title?: string;

  @optional("Initial Markdown body for the collaborative document")
  initial_content?: string;
}

export class DocumentEvents {
  @event("Emitted when a new text-anchored comment is created")
  "document.comment_created"!: DocumentComment;

  @event("Emitted when a comment is edited, resolved, reopened, or updated with reply metadata")
  "document.comment_updated"!: DocumentComment;

  @event("Emitted when a top-level comment is deleted")
  "document.comment_deleted"!: DocumentComment;

  @event("Emitted when a reply is posted on a comment thread")
  "document.comment_reply_created"!: DocumentComment;

  @event("Emitted when a reply on a comment thread is edited")
  "document.comment_reply_updated"!: DocumentComment;

  @event("Emitted when a reply on a comment thread is deleted")
  "document.comment_reply_deleted"!: DocumentComment;

  @event("Emitted to wake an already-subscribed agent on a new reply in a comment thread")
  "document.comment_agent_prompt"!: CommentAgentPromptEvent;

  @event("Emitted when an agent updates its live progress status on a comment thread")
  "document.agent_status_updated"!: AgentStatus;
}

export interface OpenedDocument {
  objectId: string;
  kind: string;
  latestSeq: number;
}

export interface DocumentSnapshotResult {
  objectId: string;
  seq: number;
  title: string;
  markdown: string;
}

export interface DocumentMutationResult {
  objectId: string;
  seq: number;
  title: string;
  markdown: string;
}

interface StoredComment {
  id: string;
  comment_id: string | null;
  author_id: string;
  author_kind: UserKind;
  body: string;
  anchor: CommentAnchor | null;
  status: CommentStatus;
  resolved_by: string | null;
  resolved_at: string | null;
  mention_ids: string[];
  edited_at: string | null;
  reply_count: number;
  last_reply_at: string | null;
  reply_author_ids: string[];
  subscribed_agent_ids: string[];
}

interface StoredAgentStatus {
  comment_id: string;
  agent_id: string;
  state: AgentStatusState;
  summary: string;
  detail: string | null;
  updated_at: string;
}

const DEFAULT_TITLE = "Untitled Document";
const DEFAULT_BODY =
  "# Welcome to Collaborative Documents\n\nEdit together in real time. Try formatting with **bold**, *italic*, headings, lists, or quotes.\n";

const COMMENTS_COLLECTION = "comments";
const AGENT_STATUS_COLLECTION = "agent_status";
const DEFAULT_PAGE_LIMIT = 50;
const MAX_PAGE_LIMIT = 100;
const MAX_BODY_LENGTH = 16_000;
const MAX_QUOTE_LENGTH = 500;
const MAX_ANCHOR_CONTEXT_LENGTH = 64;
const MAX_STATUS_SUMMARY_LENGTH = 240;
const MAX_STATUS_DETAIL_LENGTH = 2_000;
const MAX_REPLY_AUTHORS = 6;
const VALID_STATUS_STATES: ReadonlySet<string> = new Set(["thinking", "working", "done", "error"]);
const VALID_COMMENT_FILTERS: ReadonlySet<string> = new Set(["open", "resolved", "all"]);

type DocSnap = InferLiveSnapshot<typeof DocumentSchema.roots>;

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
    throw CanopyError.invalidArgument("comment body must be a string");
  }

  const trimmed = body.trim();

  if (trimmed.length === 0) {
    throw CanopyError.invalidArgument("comment body cannot be empty");
  }

  if (trimmed.length > MAX_BODY_LENGTH) {
    throw CanopyError.invalidArgument(`comment body exceeds ${MAX_BODY_LENGTH} characters`);
  }

  return trimmed;
}

function validateAnchor(quote: string, prefix?: string, suffix?: string): CommentAnchor {
  if (typeof quote !== "string") {
    throw CanopyError.invalidArgument("anchor quote must be a string");
  }

  const normalizedQuote = quote.trim();

  if (normalizedQuote.length === 0) {
    throw CanopyError.invalidArgument("comments must be anchored to selected document text");
  }

  if (normalizedQuote.length > MAX_QUOTE_LENGTH) {
    throw CanopyError.invalidArgument(`anchor quote exceeds ${MAX_QUOTE_LENGTH} characters`);
  }

  const safePrefix =
    typeof prefix === "string"
      ? prefix.slice(-MAX_ANCHOR_CONTEXT_LENGTH)
      : "";
  const safeSuffix =
    typeof suffix === "string"
      ? suffix.slice(0, MAX_ANCHOR_CONTEXT_LENGTH)
      : "";

  return {
    quote: normalizedQuote,
    prefix: safePrefix,
    suffix: safeSuffix,
  };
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

function normalizeMentionIds(mentionIds?: string[]): string[] {
  if (!Array.isArray(mentionIds) || mentionIds.length === 0) {
    return [];
  }

  const deduped = new Set<string>();

  for (const id of mentionIds) {
    if (typeof id === "string" && id.trim().length > 0 && id.length <= 80) {
      deduped.add(id.trim());
    }
  }

  return Array.from(deduped).slice(0, 20);
}

function commentThreadCollection(commentId: string): string {
  return `comment_thread:${validateId(commentId, "comment id")}`;
}

function commentKey(
  id: string,
  commentId?: string | null,
): { collectionKey: string; rangeKey: string } {
  const validId = validateId(id, "comment id");

  if (commentId) {
    return { collectionKey: commentThreadCollection(commentId), rangeKey: validId };
  }

  return { collectionKey: COMMENTS_COLLECTION, rangeKey: validId };
}

function agentStatusKey(
  commentId: string,
  agentId: string,
): { collectionKey: string; rangeKey: string } {
  return {
    collectionKey: AGENT_STATUS_COLLECTION,
    rangeKey: `${validateId(commentId, "comment id")}:${agentId}`,
  };
}

function toComment(obj: StoredObject<StoredComment>): DocumentComment {
  return {
    id: obj.value.id,
    comment_id: obj.value.comment_id ?? null,
    author_id: obj.value.author_id,
    author_kind: obj.value.author_kind ?? "human",
    body: obj.value.body,
    anchor: obj.value.anchor ?? null,
    status: obj.value.status === "resolved" ? "resolved" : "open",
    resolved_by: obj.value.resolved_by ?? null,
    resolved_at: obj.value.resolved_at ?? null,
    mention_ids: Array.isArray(obj.value.mention_ids) ? obj.value.mention_ids : [],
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
    comment_id: obj.value.comment_id,
    agent_id: obj.value.agent_id,
    state: obj.value.state,
    summary: obj.value.summary,
    detail: obj.value.detail ?? null,
    updated_at: obj.value.updated_at ?? obj.updatedAt ?? obj.createdAt,
    revision: obj.revision,
  };
}

function commonSuffixLength(a: string, b: string): number {
  const maxLen = Math.min(a.length, b.length);
  let matched = 0;

  while (matched < maxLen && a[a.length - 1 - matched] === b[b.length - 1 - matched]) {
    matched += 1;
  }

  return matched;
}

function commonPrefixLength(a: string, b: string): number {
  const maxLen = Math.min(a.length, b.length);
  let matched = 0;

  while (matched < maxLen && a[matched] === b[matched]) {
    matched += 1;
  }

  return matched;
}

function findExcerptMatchIndex(
  markdown: string,
  target: string,
  prefix?: string,
  suffix?: string,
): number {
  const matches: number[] = [];
  let searchFrom = 0;

  while (searchFrom <= markdown.length - target.length) {
    const idx = markdown.indexOf(target, searchFrom);

    if (idx === -1) {
      break;
    }

    matches.push(idx);
    searchFrom = idx + 1;
  }

  if (matches.length === 0) {
    throw CanopyError.notFound(
      "target excerpt not found in document; call get_document to inspect current Markdown",
    );
  }

  if (matches.length === 1) {
    return matches[0];
  }

  const wantedPrefix = typeof prefix === "string" ? prefix : "";
  const wantedSuffix = typeof suffix === "string" ? suffix : "";

  if (wantedPrefix.length === 0 && wantedSuffix.length === 0) {
    throw CanopyError.invalidArgument(
      `target excerpt matched ${matches.length} locations; provide prefix/suffix or a longer target`,
    );
  }

  let bestIdx = -1;
  let bestScore = -1;
  let tied = false;

  for (const idx of matches) {
    const before = markdown.slice(Math.max(0, idx - wantedPrefix.length), idx);
    const after = markdown.slice(idx + target.length, idx + target.length + wantedSuffix.length);
    const score =
      (wantedPrefix.length > 0 ? commonSuffixLength(before, wantedPrefix) : 0) +
      (wantedSuffix.length > 0 ? commonPrefixLength(after, wantedSuffix) : 0);

    if (score > bestScore) {
      bestScore = score;
      bestIdx = idx;
      tied = false;
    } else if (score === bestScore) {
      tied = true;
    }
  }

  if (bestIdx === -1 || bestScore === 0 || tied) {
    throw CanopyError.invalidArgument(
      `target excerpt matched ${matches.length} locations and could not be uniquely disambiguated`,
    );
  }

  return bestIdx;
}

@service("Real-time collaborative rich text document backed by Canopy LiveObjects with anchored comments", {
  config: DocumentConfig,
  events: DocumentEvents,
})
export default class DocumentService extends CanopyPlugin<{
  config: DocumentConfig;
  events: DocumentEvents;
}> {
  private async ensureDocument() {
    const defaultTitle =
      typeof this.config?.title === "string" && this.config.title.trim().length > 0
        ? this.config.title.trim()
        : DEFAULT_TITLE;

    const defaultBody =
      typeof this.config?.initial_content === "string"
        ? this.config.initial_content
        : DEFAULT_BODY;

    return this.runtime.getOrCreateLiveObject({
      name: MAIN_DOC_NAME,
      kind: DocumentSchema.kind,
      initial: buildLiveOps(DocumentSchema, (tx) => {
        tx.meta.set("title", defaultTitle);
        tx.body.insert(0, defaultBody);
      }),
    });
  }

  private async currentAuthor(): Promise<{ kind: UserKind; displayName: string }> {
    const users = await this.runtime.getUsers([this.userId]);
    const user = users[0];

    return {
      kind: user?.kind ?? "human",
      displayName: user?.displayName ?? this.userId,
    };
  }

  @rpc("Open or initialize this plugin's collaborative LiveObject document")
  async open_document(): Promise<OpenedDocument> {
    const record = await this.ensureDocument();

    return {
      objectId: record.id,
      kind: record.kind,
      latestSeq: record.latestSeq,
    };
  }

  @rpc("Read the current title and Markdown content of the collaborative document")
  async get_document(): Promise<DocumentSnapshotResult> {
    const record = await this.ensureDocument();
    const snapshot = await this.runtime.readLiveObject<Partial<DocSnap>>(record.id);

    if (!snapshot) {
      throw CanopyError.notFound("document live object not found");
    }

    return {
      objectId: record.id,
      seq: snapshot.seq,
      title: snapshot.value?.meta?.title ?? DEFAULT_TITLE,
      markdown: snapshot.value?.body ?? "",
    };
  }

  @rpc("Update the collaborative document title")
  async update_title(
    @param("New document title", { minLength: 1, maxLength: 200 }) title: string,
  ): Promise<DocumentMutationResult> {
    const trimmed = title.trim();

    if (trimmed.length === 0 || trimmed.length > 200) {
      throw CanopyError.invalidArgument("title must be between 1 and 200 characters");
    }

    const record = await this.ensureDocument();
    const mutated = await this.runtime.mutateLiveObject(
      record.id,
      buildLiveOps(DocumentSchema, (tx) => {
        tx.meta.set("title", trimmed);
      }),
    );

    await this.runtime.updateMetadata({ title: trimmed });

    const snapshot = await this.runtime.readLiveObject<Partial<DocSnap>>(record.id);

    return {
      objectId: record.id,
      seq: mutated.seq,
      title: snapshot?.value?.meta?.title ?? trimmed,
      markdown: snapshot?.value?.body ?? "",
    };
  }

  @rpc("Append a new Markdown section to the collaborative document")
  async append_section(
    @param("Section heading") heading: string,
    @param("Section Markdown content") body: string,
  ): Promise<DocumentMutationResult> {
    const cleanHeading = heading.trim();

    if (cleanHeading.length === 0) {
      throw CanopyError.invalidArgument("heading cannot be empty");
    }

    const record = await this.ensureDocument();
    const current = await this.runtime.readLiveObject<Partial<DocSnap>>(record.id);
    const existingBody = current?.value?.body ?? "";
    const separator =
      existingBody.length === 0
        ? ""
        : existingBody.endsWith("\n\n")
          ? ""
          : existingBody.endsWith("\n")
            ? "\n"
            : "\n\n";
    const section = `${separator}## ${cleanHeading}\n\n${body.trim()}\n`;
    const nextBody = `${existingBody}${section}`;

    const mutated = await this.runtime.mutateLiveObject(
      record.id,
      buildLiveOps(DocumentSchema, (tx) => {
        tx.body.update(nextBody);
      }),
    );

    return {
      objectId: record.id,
      seq: mutated.seq,
      title: current?.value?.meta?.title ?? DEFAULT_TITLE,
      markdown: nextBody,
    };
  }

  @rpc("Replace a specific Markdown excerpt in the collaborative document without rewriting unrelated sections")
  async replace_excerpt(
    @param("Exact Markdown excerpt to replace") target: string,
    @param("Replacement Markdown text (pass empty string to delete the excerpt)") replacement: string,
    @param("Optional text immediately preceding the target to disambiguate repeated occurrences", {
      optional: true,
    })
    prefix?: string,
    @param("Optional text immediately following the target to disambiguate repeated occurrences", {
      optional: true,
    })
    suffix?: string,
  ): Promise<DocumentMutationResult> {
    if (typeof target !== "string" || target.length === 0) {
      throw CanopyError.invalidArgument("target excerpt cannot be empty");
    }

    if (typeof replacement !== "string") {
      throw CanopyError.invalidArgument("replacement must be a string");
    }

    const record = await this.ensureDocument();
    const current = await this.runtime.readLiveObject<Partial<DocSnap>>(record.id);
    const existingBody = current?.value?.body ?? "";
    const matchIdx = findExcerptMatchIndex(existingBody, target, prefix, suffix);
    const nextBody =
      existingBody.slice(0, matchIdx) + replacement + existingBody.slice(matchIdx + target.length);

    const mutated = await this.runtime.mutateLiveObject(
      record.id,
      buildLiveOps(DocumentSchema, (tx) => {
        tx.body.update(nextBody);
      }),
    );

    return {
      objectId: record.id,
      seq: mutated.seq,
      title: current?.value?.meta?.title ?? DEFAULT_TITLE,
      markdown: nextBody,
    };
  }

  @rpc("Replace the full Markdown content of the collaborative document")
  async replace_content(
    @param("Replacement Markdown content") markdown: string,
  ): Promise<DocumentMutationResult> {
    const record = await this.ensureDocument();
    const current = await this.runtime.readLiveObject<Partial<DocSnap>>(record.id);

    const mutated = await this.runtime.mutateLiveObject(
      record.id,
      buildLiveOps(DocumentSchema, (tx) => {
        tx.body.update(markdown);
      }),
    );

    return {
      objectId: record.id,
      seq: mutated.seq,
      title: current?.value?.meta?.title ?? DEFAULT_TITLE,
      markdown,
    };
  }

  @rpc("List text-anchored comments on this document")
  async list_comments(
    @param("Maximum number of comments to return", { optional: true }) limit?: number,
    @param("Pagination cursor from a previous call", { optional: true }) cursor?: string,
    @param("Optional status filter", { optional: true, enum: ["open", "resolved", "all"] })
    status?: CommentStatus | "all",
  ): Promise<CommentPage> {
    if (status !== undefined && !VALID_COMMENT_FILTERS.has(status)) {
      throw CanopyError.invalidArgument("status must be open, resolved, or all");
    }

    const page = await this.runtime.queryObjects<StoredComment>({
      collectionKey: COMMENTS_COLLECTION,
      limit: normalizeLimit(limit),
      direction: "asc",
      after: cursor ? { rangeKey: validateId(cursor, "cursor") } : undefined,
    });

    const comments = page.objects
      .map(toComment)
      .filter((comment) => !status || status === "all" || comment.status === status);

    return {
      comments,
      next_cursor: page.next?.rangeKey ?? null,
    };
  }

  @rpc("List replies in a comment thread")
  async list_comment_thread(
    @param("Parent comment ID") comment_id: string,
    @param("Maximum number of replies to return", { optional: true }) limit?: number,
    @param("Pagination cursor from a previous call", { optional: true }) cursor?: string,
  ): Promise<CommentPage> {
    const validCommentId = validateId(comment_id, "comment id");

    const page = await this.runtime.queryObjects<StoredComment>({
      collectionKey: commentThreadCollection(validCommentId),
      limit: normalizeLimit(limit),
      direction: "asc",
      after: cursor ? { rangeKey: validateId(cursor, "cursor") } : undefined,
    });

    return {
      comments: page.objects.map(toComment),
      next_cursor: page.next?.rangeKey ?? null,
    };
  }

  @rpc("Create a text-anchored comment on the document; mentioning an active agent starts a session")
  async create_comment(
    @param("Exact selected document text the comment is anchored to") quote: string,
    @param("Markdown comment body") body: string,
    @param("Optional text immediately preceding the quote for disambiguation", { optional: true })
    prefix?: string,
    @param("Optional text immediately following the quote for disambiguation", { optional: true })
    suffix?: string,
    @param("Optional user or agent IDs mentioned in this comment", {
      optional: true,
      items: String,
    })
    mention_ids?: string[],
  ): Promise<DocumentComment> {
    const trimmed = validateBody(body);
    const anchor = validateAnchor(quote, prefix, suffix);
    const rawMentionIds = normalizeMentionIds(mention_ids);
    const { kind: authorKind, displayName: authorName } = await this.currentAuthor();

    const mentionedUsers = rawMentionIds.length > 0 ? await this.runtime.getUsers(rawMentionIds) : [];
    const validMentionIds = mentionedUsers.map((user) => user.id);

    const mentionedAgents = mentionedUsers.filter(
      (user) => user.kind === "agent" && user.status === "active" && user.id !== this.userId,
    );

    const id = newSortableId();

    const stored = await this.runtime.putObject<StoredComment>({
      key: commentKey(id),
      value: {
        id,
        comment_id: null,
        author_id: this.userId,
        author_kind: authorKind,
        body: trimmed,
        anchor,
        status: "open",
        resolved_by: null,
        resolved_at: null,
        mention_ids: validMentionIds,
        edited_at: null,
        reply_count: 0,
        last_reply_at: null,
        reply_author_ids: [],
        subscribed_agent_ids: mentionedAgents.map((agent) => agent.id),
      },
    });

    const comment = toComment(stored);
    this.emitEvent("document.comment_created", comment);

    for (const agent of mentionedAgents) {
      await this.startCommentAgentSession(
        comment.id,
        anchor,
        agent.id,
        agent.displayName,
        authorName,
        trimmed,
      );
    }

    return comment;
  }

  @rpc("Post a reply inside a comment thread; auto-prompts subscribed agents and starts sessions for newly mentioned agents")
  async reply_comment(
    @param("Parent comment ID") comment_id: string,
    @param("Markdown reply body") body: string,
    @param("Optional user or agent IDs mentioned in this reply", {
      optional: true,
      items: String,
    })
    mention_ids?: string[],
  ): Promise<DocumentComment> {
    const validCommentId = validateId(comment_id, "comment id");
    const trimmed = validateBody(body);
    const rawMentionIds = normalizeMentionIds(mention_ids);

    const parent = await this.runtime.getObject<StoredComment>(commentKey(validCommentId));

    if (parent === null) {
      throw CanopyError.notFound("parent comment not found");
    }

    const { kind: authorKind, displayName: authorName } = await this.currentAuthor();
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

    const storedReply = await this.runtime.putObject<StoredComment>({
      key: commentKey(id, validCommentId),
      value: {
        id,
        comment_id: validCommentId,
        author_id: this.userId,
        author_kind: authorKind,
        body: trimmed,
        anchor: null,
        status: "open",
        resolved_by: null,
        resolved_at: null,
        mention_ids: validMentionIds,
        edited_at: null,
        reply_count: 0,
        last_reply_at: null,
        reply_author_ids: [],
        subscribed_agent_ids: [],
      },
    });

    const replyComment = toComment(storedReply);

    const nextReplyAuthors = parent.value.reply_author_ids.includes(this.userId)
      ? parent.value.reply_author_ids
      : [...parent.value.reply_author_ids, this.userId].slice(-MAX_REPLY_AUTHORS);

    const updatedParent = await this.runtime.putObject<StoredComment>({
      key: commentKey(validCommentId),
      value: {
        ...parent.value,
        reply_count: (parent.value.reply_count ?? 0) + 1,
        last_reply_at: replyComment.created_at,
        reply_author_ids: nextReplyAuthors,
        subscribed_agent_ids: nextSubscribedAgentIds,
      },
    });

    this.emitEvent("document.comment_updated", toComment(updatedParent));
    this.emitEvent("document.comment_reply_created", replyComment);

    const quote = parent.value.anchor?.quote ?? "";

    for (const agentId of existingSubscribed) {
      if (agentId === this.userId) {
        continue;
      }

      this.emitEvent("document.comment_agent_prompt", {
        comment_id: validCommentId,
        agent_id: agentId,
        reply_id: replyComment.id,
        author_id: this.userId,
        author_name: authorName,
        author_kind: authorKind,
        body: trimmed,
        quote,
      });
    }

    for (const agent of newlyMentionedAgents) {
      await this.startCommentAgentSession(
        validCommentId,
        parent.value.anchor ?? { quote: "", prefix: "", suffix: "" },
        agent.id,
        agent.displayName,
        authorName,
        trimmed,
        parent.value.body,
      );
    }

    if (authorKind === "agent") {
      await this.writeAgentStatus(validCommentId, this.userId, "done", "", null);
    }

    return replyComment;
  }

  @rpc("Edit an existing comment or thread reply (author only)")
  async edit_comment(
    @param("Comment or reply ID") id: string,
    @param("Updated Markdown body") body: string,
    @param("Parent comment ID when editing a reply", { optional: true }) comment_id?: string,
  ): Promise<DocumentComment> {
    const trimmed = validateBody(body);
    const key = commentKey(id, comment_id);
    const existing = await this.runtime.getObject<StoredComment>(key);

    if (existing === null) {
      throw CanopyError.notFound("comment not found");
    }

    if (existing.value.author_id !== this.userId) {
      throw CanopyError.permissionDenied("only the author can edit this comment");
    }

    const stored = await this.runtime.putObject<StoredComment>({
      key,
      value: {
        ...existing.value,
        body: trimmed,
        edited_at: new Date().toISOString(),
      },
    });

    const comment = toComment(stored);
    this.emitEvent(comment_id ? "document.comment_reply_updated" : "document.comment_updated", comment);

    return comment;
  }

  @rpc("Delete an existing comment or thread reply (author only)")
  async delete_comment(
    @param("Comment or reply ID") id: string,
    @param("Parent comment ID when deleting a reply", { optional: true }) comment_id?: string,
  ): Promise<DocumentComment | null> {
    const key = commentKey(id, comment_id);
    const existing = await this.runtime.getObject<StoredComment>(key);

    if (existing === null) {
      return null;
    }

    if (existing.value.author_id !== this.userId) {
      throw CanopyError.permissionDenied("only the author can delete this comment");
    }

    const deleted = await this.runtime.deleteObject<StoredComment>(key);

    if (deleted === null) {
      return null;
    }

    const comment = toComment(deleted);

    if (comment_id) {
      const parent = await this.runtime.getObject<StoredComment>(commentKey(comment_id));

      if (parent !== null) {
        const updatedParent = await this.runtime.putObject<StoredComment>({
          key: commentKey(comment_id),
          value: {
            ...parent.value,
            reply_count: Math.max(0, (parent.value.reply_count ?? 0) - 1),
          },
        });

        this.emitEvent("document.comment_updated", toComment(updatedParent));
      }

      this.emitEvent("document.comment_reply_deleted", comment);
    } else {
      this.emitEvent("document.comment_deleted", comment);
    }

    return comment;
  }

  @rpc("Mark a top-level comment thread as resolved")
  async resolve_comment(@param("Comment ID") comment_id: string): Promise<DocumentComment> {
    const validCommentId = validateId(comment_id, "comment id");
    const key = commentKey(validCommentId);
    const existing = await this.runtime.getObject<StoredComment>(key);

    if (existing === null) {
      throw CanopyError.notFound("comment not found");
    }

    const stored = await this.runtime.putObject<StoredComment>({
      key,
      value: {
        ...existing.value,
        status: "resolved",
        resolved_by: this.userId,
        resolved_at: new Date().toISOString(),
      },
    });

    const comment = toComment(stored);
    this.emitEvent("document.comment_updated", comment);

    return comment;
  }

  @rpc("Reopen a previously resolved comment thread")
  async reopen_comment(@param("Comment ID") comment_id: string): Promise<DocumentComment> {
    const validCommentId = validateId(comment_id, "comment id");
    const key = commentKey(validCommentId);
    const existing = await this.runtime.getObject<StoredComment>(key);

    if (existing === null) {
      throw CanopyError.notFound("comment not found");
    }

    const stored = await this.runtime.putObject<StoredComment>({
      key,
      value: {
        ...existing.value,
        status: "open",
        resolved_by: null,
        resolved_at: null,
      },
    });

    const comment = toComment(stored);
    this.emitEvent("document.comment_updated", comment);

    return comment;
  }

  @rpc("Overwrite the caller's live progress status on a comment thread (intended for agents)")
  async update_agent_status(
    @param("Comment ID") comment_id: string,
    @param("Short status summary (empty string to clear)") summary: string,
    @param("Status state", { optional: true, enum: ["thinking", "working", "done", "error"] })
    state?: AgentStatusState,
    @param("Optional longer progress detail", { optional: true }) detail?: string,
  ): Promise<AgentStatus> {
    const validCommentId = validateId(comment_id, "comment id");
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

    return this.writeAgentStatus(
      validCommentId,
      this.userId,
      nextState,
      trimmedSummary,
      trimmedDetail,
    );
  }

  @rpc("List live agent progress statuses, optionally scoped to a single comment thread")
  async list_agent_statuses(
    @param("Optional comment ID filter", { optional: true }) comment_id?: string,
  ): Promise<AgentStatus[]> {
    const range = comment_id
      ? {
          start: `${validateId(comment_id, "comment id")}:`,
          end: `${validateId(comment_id, "comment id")}:\uffff`,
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

  private async startCommentAgentSession(
    commentId: string,
    anchor: CommentAnchor,
    agentId: string,
    agentDisplayName: string,
    authorName: string,
    commentBody: string,
    parentBody?: string,
  ): Promise<void> {
    let docTitle = DEFAULT_TITLE;

    try {
      const record = await this.ensureDocument();
      const snapshot = await this.runtime.readLiveObject<Partial<DocSnap>>(record.id);

      if (snapshot?.value?.meta?.title) {
        docTitle = snapshot.value.meta.title;
      }
    } catch {
      // Fall back to default title if reading the live snapshot fails.
    }

    const lines = [
      `You (${agentDisplayName}) were mentioned in a comment on Canopy document "${docTitle}" (plugin instance ${this.instanceId}) by ${authorName}.`,
      `- Comment ID: ${commentId}`,
    ];

    if (anchor.quote.length > 0) {
      lines.push(`- Anchored document excerpt: "${anchor.quote}"`);

      if (anchor.prefix.length > 0 || anchor.suffix.length > 0) {
        lines.push(`- Surrounding context: ...${anchor.prefix}[${anchor.quote}]${anchor.suffix}...`);
      }
    }

    if (parentBody !== undefined) {
      lines.push(`- Original comment:`, parentBody, `- Mentioned in reply:`, commentBody);
    } else {
      lines.push(`- Comment:`, commentBody);
    }

    lines.push(
      ``,
      `Use your Canopy MCP tools on plugin instance ${this.instanceId}:`,
      `- Call \`update_agent_status\` with comment_id="${commentId}" as soon as you pick up a request and as you make progress (each call overwrites the previous status).`,
      `- Call \`get_document\` to read the current full Markdown document, and \`list_comment_thread\` with comment_id="${commentId}" if you need full thread context.`,
      `- If the comment asks you to edit or improve the document, use \`replace_excerpt\` with exact Markdown from \`get_document\` (plus optional prefix/suffix if repeated) for targeted edits, \`append_section\` to add a new section, \`update_title\` to rename, or \`replace_content\` for full rewrites. Live edits stream immediately to open editors.`,
      `- Call \`reply_comment\` with comment_id="${commentId}" to post your Markdown response or summarize the edits you made (this automatically clears your status). Leave resolving the comment to a human unless explicitly asked to resolve it.`,
      ``,
      `Note: You will be prompted on subsequent replies in this comment thread. If you are engaged in a back-and-forth with another agent, determine when no further action is needed and stop responding to avoid loops.`,
    );

    await this.runtime.createAgentSession({
      agentId,
      prompt: lines.join("\n"),
      context: {
        plugin_instance_id: this.instanceId,
        comment_id: commentId,
        quote: anchor.quote,
      },
      subscriptions: [
        {
          eventName: "document.comment_agent_prompt",
          filter: {
            comment_id: commentId,
            agent_id: agentId,
          },
        },
      ],
    });
  }

  private async writeAgentStatus(
    commentId: string,
    agentId: string,
    state: AgentStatusState,
    summary: string,
    detail: string | null,
  ): Promise<AgentStatus> {
    const stored = await this.runtime.putObject<StoredAgentStatus>({
      key: agentStatusKey(commentId, agentId),
      value: {
        comment_id: commentId,
        agent_id: agentId,
        state,
        summary,
        detail,
        updated_at: new Date().toISOString(),
      },
    });

    const status = toAgentStatus(stored);
    this.emitEvent("document.agent_status_updated", status);

    return status;
  }
}
