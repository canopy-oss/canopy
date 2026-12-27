import type { RichNodeJSON } from "nsh/base";
import type { UserProfile } from "@canopy-oss/plugin-sdk/client";
import type { AgentStatus, CommentAnchor, CommentPage, DocumentComment } from "./service";

const ANCHOR_CONTEXT_CHARS = 48;
const MAX_ANCHOR_QUOTE_CHARS = 500;

const LEAF_NODE_TYPES: ReadonlySet<string> = new Set([
  "hardBreak",
  "horizontalRule",
  "image",
]);

const TEXTBLOCK_NODE_TYPES: ReadonlySet<string> = new Set([
  "paragraph",
  "heading",
  "codeBlock",
]);

export interface DocTextIndex {
  readonly text: string;
  readonly charDocPos: readonly number[];
  readonly charDocEnd: readonly number[];
}

export interface ResolvedAnchorRange {
  readonly from: number;
  readonly to: number;
}

export interface SelectionAnchor extends CommentAnchor {
  readonly from: number;
  readonly to: number;
}

export function buildDocTextIndex(doc: RichNodeJSON | null | undefined): DocTextIndex {
  if (!doc) {
    return { text: "", charDocPos: [], charDocEnd: [] };
  }

  let text = "";
  const charDocPos: number[] = [];
  const charDocEnd: number[] = [];
  let pos = 0;
  let hasEmittedTextBlock = false;

  const visitChildren = (children: readonly RichNodeJSON[] | undefined) => {
    if (!children) {
      return;
    }

    for (const child of children) {
      visitNode(child);
    }
  };

  const visitNode = (node: RichNodeJSON) => {
    if (node.type === "text" && typeof node.text === "string") {
      for (let i = 0; i < node.text.length; i += 1) {
        text += node.text[i];
        charDocPos.push(pos + i);
        charDocEnd.push(pos + i + 1);
      }

      pos += node.text.length;
      return;
    }

    if (LEAF_NODE_TYPES.has(node.type)) {
      if (node.type === "hardBreak") {
        text += "\n";
        charDocPos.push(pos);
        charDocEnd.push(pos + 1);
      }

      pos += 1;
      return;
    }

    const isTextBlock = TEXTBLOCK_NODE_TYPES.has(node.type);

    if (isTextBlock) {
      if (hasEmittedTextBlock) {
        text += "\n";
        charDocPos.push(pos);
        charDocEnd.push(pos + 1);
      }

      hasEmittedTextBlock = true;
    }

    // Non-root container nodes occupy 1 opening token + children + 1 closing token.
    pos += 1;
    visitChildren(node.content);
    pos += 1;
  };

  if (doc.type === "doc") {
    visitChildren(doc.content);
  } else {
    visitNode(doc);
  }

  return { text, charDocPos, charDocEnd };
}

export function extractAnchorFromSelection(
  index: DocTextIndex,
  from: number,
  to: number,
): SelectionAnchor | null {
  const startPos = Math.min(from, to);
  const endPos = Math.max(from, to);

  if (startPos >= endPos || index.text.length === 0) {
    return null;
  }

  let startIdx = -1;
  let endIdx = -1;

  for (let i = 0; i < index.charDocPos.length; i += 1) {
    const cStart = index.charDocPos[i];
    const cEnd = index.charDocEnd[i];

    if (cEnd <= startPos) {
      continue;
    }

    if (cStart >= endPos) {
      break;
    }

    if (startIdx === -1) {
      startIdx = i;
    }

    endIdx = i + 1;
  }

  if (startIdx === -1 || endIdx <= startIdx) {
    return null;
  }

  while (startIdx < endIdx && /\s/.test(index.text[startIdx])) {
    startIdx += 1;
  }

  while (endIdx > startIdx && /\s/.test(index.text[endIdx - 1])) {
    endIdx -= 1;
  }

  if (endIdx <= startIdx) {
    return null;
  }

  if (endIdx - startIdx > MAX_ANCHOR_QUOTE_CHARS) {
    endIdx = startIdx + MAX_ANCHOR_QUOTE_CHARS;

    while (endIdx > startIdx && /\s/.test(index.text[endIdx - 1])) {
      endIdx -= 1;
    }
  }

  const quote = index.text.slice(startIdx, endIdx);

  if (quote.length === 0) {
    return null;
  }

  const prefix = index.text.slice(Math.max(0, startIdx - ANCHOR_CONTEXT_CHARS), startIdx);
  const suffix = index.text.slice(endIdx, endIdx + ANCHOR_CONTEXT_CHARS);

  return {
    quote,
    prefix,
    suffix,
    from: index.charDocPos[startIdx],
    to: index.charDocEnd[endIdx - 1],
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

function findNormalizedMatches(
  text: string,
  quote: string,
): Array<{ start: number; end: number }> {
  const normChars: string[] = [];
  const origStart: number[] = [];
  const origEnd: number[] = [];

  let i = 0;

  while (i < text.length) {
    if (/\s/.test(text[i])) {
      const wsStart = i;

      while (i < text.length && /\s/.test(text[i])) {
        i += 1;
      }

      normChars.push(" ");
      origStart.push(wsStart);
      origEnd.push(i);
    } else {
      normChars.push(text[i]);
      origStart.push(i);
      origEnd.push(i + 1);
      i += 1;
    }
  }

  const normText = normChars.join("");
  const normQuote = quote.replace(/\s+/g, " ").trim();

  if (normQuote.length === 0) {
    return [];
  }

  const results: Array<{ start: number; end: number }> = [];
  let searchFrom = 0;

  while (searchFrom <= normText.length - normQuote.length) {
    const idx = normText.indexOf(normQuote, searchFrom);

    if (idx === -1) {
      break;
    }

    const endNormIdx = idx + normQuote.length - 1;
    results.push({
      start: origStart[idx],
      end: origEnd[endNormIdx],
    });
    searchFrom = idx + 1;
  }

  return results;
}

export function resolveAnchorInDoc(
  index: DocTextIndex,
  anchor: CommentAnchor | null | undefined,
): ResolvedAnchorRange | null {
  if (!anchor || anchor.quote.length === 0 || index.text.length === 0) {
    return null;
  }

  const candidates: Array<{ start: number; end: number }> = [];
  let searchFrom = 0;

  while (searchFrom <= index.text.length - anchor.quote.length) {
    const idx = index.text.indexOf(anchor.quote, searchFrom);

    if (idx === -1) {
      break;
    }

    candidates.push({ start: idx, end: idx + anchor.quote.length });
    searchFrom = idx + 1;
  }

  const matches =
    candidates.length > 0 ? candidates : findNormalizedMatches(index.text, anchor.quote);

  if (matches.length === 0) {
    return null;
  }

  let best = matches[0];

  if (matches.length > 1) {
    let bestScore = -1;

    for (const candidate of matches) {
      const before = index.text.slice(
        Math.max(0, candidate.start - anchor.prefix.length),
        candidate.start,
      );
      const after = index.text.slice(candidate.end, candidate.end + anchor.suffix.length);
      const score =
        commonSuffixLength(before, anchor.prefix) + commonPrefixLength(after, anchor.suffix);

      if (score > bestScore) {
        bestScore = score;
        best = candidate;
      }
    }
  }

  if (best.start < 0 || best.end <= best.start || best.end > index.charDocEnd.length) {
    return null;
  }

  const from = index.charDocPos[best.start];
  const to = index.charDocEnd[best.end - 1];

  if (from >= to) {
    return null;
  }

  return { from, to };
}

export class CommentStore {
  readonly items: Map<string, DocumentComment>;
  readonly nextCursor: string | null;

  constructor(
    items: Map<string, DocumentComment> = new Map(),
    nextCursor: string | null = null,
  ) {
    this.items = items;
    this.nextCursor = nextCursor;
  }

  static fromPage(page: CommentPage): CommentStore {
    const items = new Map<string, DocumentComment>();

    for (const comment of page.comments) {
      items.set(comment.id, comment);
    }

    return new CommentStore(items, page.next_cursor);
  }

  get(id: string): DocumentComment | null {
    return this.items.get(id) ?? null;
  }

  upsert(comment: DocumentComment): CommentStore {
    const existing = this.items.get(comment.id);

    if (existing && comment.revision < existing.revision) {
      return this;
    }

    const next = new Map(this.items);
    next.set(comment.id, comment);

    return new CommentStore(next, this.nextCursor);
  }

  remove(id: string): CommentStore {
    if (!this.items.has(id)) {
      return this;
    }

    const next = new Map(this.items);
    next.delete(id);

    return new CommentStore(next, this.nextCursor);
  }

  ordered(): DocumentComment[] {
    const list = Array.from(this.items.values());

    list.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));

    return list;
  }

  openCount(): number {
    let count = 0;

    for (const comment of this.items.values()) {
      if (comment.status === "open") {
        count += 1;
      }
    }

    return count;
  }

  resolvedCount(): number {
    let count = 0;

    for (const comment of this.items.values()) {
      if (comment.status === "resolved") {
        count += 1;
      }
    }

    return count;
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
      map.set(`${status.comment_id}:${status.agent_id}`, status);
    }

    return new AgentStatusStore(map);
  }

  upsert(status: AgentStatus): AgentStatusStore {
    const key = `${status.comment_id}:${status.agent_id}`;
    const existing = this.statuses.get(key);

    if (existing && status.revision < existing.revision) {
      return this;
    }

    const next = new Map(this.statuses);
    next.set(key, status);

    return new AgentStatusStore(next);
  }

  activeForComment(commentId: string): AgentStatus[] {
    const result: AgentStatus[] = [];

    for (const status of this.statuses.values()) {
      if (status.comment_id !== commentId) {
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

  return date.toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
  });
}

export function formatError(err: unknown): string {
  if (err instanceof Error) {
    return err.message;
  }

  return String(err);
}
