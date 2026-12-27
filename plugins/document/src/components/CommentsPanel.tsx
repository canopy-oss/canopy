import { platform, Scroll, signal, Text, View } from "nsh";
import { type MarkdownExtension, TextView, type TextViewCustomNode } from "nsh/base";
import {
  Alert,
  AlertDescription,
  Avatar,
  AvatarBadge,
  Badge,
  Button,
  Icon,
  Separator,
  Shimmer,
  Spinner,
  Textarea,
} from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy/plugin-sdk/client";
import {
  formatRelativeTime,
  type ResolvedAnchorRange,
  type SelectionAnchor,
} from "../comments";
import { DocIcon } from "../icons";
import type { AgentStatus, DocumentComment } from "../service";
import { CommentComposer } from "./CommentComposer";

export type CommentFilter = "open" | "resolved";

const MENTION_EXTENSIONS: MarkdownExtension[] = [
  {
    name: "mention",
    pattern: "@\\[(?P<bracket>[^\\]]+)\\]|@(?P<handle>[A-Za-z0-9_.-]+)",
  },
];

function renderCustomNode(node: TextViewCustomNode) {
  if (node.name === "mention") {
    const label = node.attributes?.bracket ?? node.attributes?.handle ?? node.text ?? "";

    return (
      <Text class="bg-primary/15 text-primary rounded px-1 py-0.5 font-medium">@{label}</Text>
    );
  }

  return <Text>{node.text ?? ""}</Text>;
}

interface CommentEntryProps {
  comment: DocumentComment;
  users: Record<string, UserProfile>;
  currentUserId: string | null;
  disabled: boolean;
  onEdit: (comment: DocumentComment, nextBody: string) => Promise<void>;
  onDelete: (comment: DocumentComment) => Promise<void>;
}

function CommentEntry(props: CommentEntryProps) {
  const editing = signal(false);
  const draft = signal("");
  const saving = signal(false);
  const isTerminal = platform.idiom === "terminal";

  const author = () => props.users[props.comment.author_id] ?? null;
  const authorName = () => author()?.displayName ?? props.comment.author_id;
  const isAgent = () => props.comment.author_kind === "agent" || author()?.kind === "agent";
  const isAuthor = () =>
    props.currentUserId !== null && props.currentUserId === props.comment.author_id;

  const startEdit = () => {
    draft.set(props.comment.body);
    editing.set(true);
  };

  const saveEdit = async () => {
    const trimmed = draft().trim();

    if (!trimmed || saving()) {
      return;
    }

    saving.set(true);

    try {
      await props.onEdit(props.comment, trimmed);
      editing.set(false);
    } finally {
      saving.set(false);
    }
  };

  return (
    <View class="gap-1.5">
      <View class="flex-row items-center justify-between gap-2 terminal:gap-1">
        <View class="flex-row items-center gap-2.5 min-w-0 flex-1 terminal:gap-1">
          {!isTerminal && (
            <Avatar
              size="sm"
              name={authorName()}
              fallbackClass={isAgent() ? "bg-primary/15 text-primary" : undefined}
            >
              {isAgent() && <AvatarBadge class="bg-primary" />}
            </Avatar>
          )}

          <View class="flex-row items-baseline gap-2 min-w-0 flex-1 flex-wrap terminal:gap-1">
            <Text class="text-sm font-semibold text-foreground truncate">{authorName()}</Text>

            {isAgent() && (
              <View class="flex-row items-center gap-1 rounded-full bg-primary/12 border border-primary/25 px-2 py-0.5 terminal:px-1 terminal:py-0 terminal:border-0">
                {!isTerminal && <DocIcon name="sparkles" size={11} class="tint-primary" />}
                <Text class="text-xs font-medium text-primary leading-none">
                  {isTerminal ? "[✦ Agent]" : "Agent"}
                </Text>
              </View>
            )}

            <Text class="text-xs text-muted-foreground/80">
              {formatRelativeTime(props.comment.created_at)}
            </Text>

            {props.comment.edited_at && (
              <Text class="text-xs text-muted-foreground/70">(edited)</Text>
            )}
          </View>
        </View>

        {isAuthor() && !editing() && !props.disabled && (
          <View class="flex-row items-center gap-0.5 shrink-0 terminal:gap-1">
            <Button
              size="xs"
              variant="ghost"
              iconOnly={!isTerminal}
              onPress={startEdit}
              tooltip="Edit"
              accessibilityLabel="Edit comment"
              class="size-7 terminal:size-auto terminal:px-0"
            >
              {isTerminal ? (
                <Text class="text-xs text-muted-foreground">Edit</Text>
              ) : (
                <DocIcon name="pencil" size={13} class="tint-muted-foreground" />
              )}
            </Button>

            <Button
              size="xs"
              variant="ghost"
              iconOnly={!isTerminal}
              onPress={() => void props.onDelete(props.comment)}
              tooltip="Delete"
              accessibilityLabel="Delete comment"
              class="size-7 terminal:size-auto terminal:px-0"
            >
              {isTerminal ? (
                <Text class="text-xs text-muted-foreground">×</Text>
              ) : (
                <DocIcon name="trash2" size={13} class="tint-muted-foreground" />
              )}
            </Button>
          </View>
        )}
      </View>

      {editing() ? (
        <View class="gap-2 pl-9 terminal:pl-0 terminal:gap-1">
          <Textarea
            value={draft()}
            size="md"
            disabled={saving()}
            onChange={({ value }) => draft.set(value)}
            class="text-sm"
          />

          <View class="flex-row items-center justify-end gap-1.5">
            <Button size="sm" variant="ghost" disabled={saving()} onPress={() => editing.set(false)}>
              <Text class="text-xs">Cancel</Text>
            </Button>
            <Button
              size="sm"
              variant="default"
              loading={saving()}
              disabled={draft().trim().length === 0 || saving()}
              onPress={() => void saveEdit()}
            >
              <Text class="text-xs">Save</Text>
            </Button>
          </View>
        </View>
      ) : (
        <View class="pl-9 terminal:pl-0">
          <TextView
            markdown={props.comment.body}
            options={{ preserveLineBreaks: true, html: false }}
            extensions={MENTION_EXTENSIONS}
            renderCustom={renderCustomNode}
            selectable
            class="text-sm leading-relaxed text-foreground/95"
          />
        </View>
      )}
    </View>
  );
}

export interface CommentsPanelProps {
  comments: readonly DocumentComment[];
  openCount: number;
  resolvedCount: number;
  filter: CommentFilter;
  activeCommentId: string | null;
  resolvedRanges: ReadonlyMap<string, ResolvedAnchorRange>;
  activeReplies: readonly DocumentComment[];
  repliesLoading: boolean;
  draftAnchor: SelectionAnchor | null;
  agentStatusesByComment: (commentId: string) => readonly AgentStatus[];
  users: Record<string, UserProfile>;
  currentUserId: string | null;
  disabled: boolean;
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onFilterChange: (filter: CommentFilter) => void;
  onSelectComment: (commentId: string) => void;
  onCreateComment: (anchor: SelectionAnchor, body: string, mentionIds: string[]) => Promise<void>;
  onCancelDraft: () => void;
  onReply: (commentId: string, body: string, mentionIds: string[]) => Promise<void>;
  onEdit: (comment: DocumentComment, nextBody: string) => Promise<void>;
  onDelete: (comment: DocumentComment) => Promise<void>;
  onResolve: (commentId: string) => Promise<void>;
  onReopen: (commentId: string) => Promise<void>;
  onClose: () => void;
}

export function CommentsPanel(props: CommentsPanelProps) {
  const isTerminal = platform.idiom === "terminal";

  return (
    <View
      class="flex-1 bg-card border-l border-border min-h-0 terminal:border-l-0"
      testID="doc-comments-panel"
    >
      {/* Panel header */}
      <View class="px-4 py-2.5 border-b border-border flex-row items-center justify-between gap-2 terminal:px-2 terminal:py-0 terminal:gap-1">
        <View class="flex-row items-center gap-2 terminal:gap-1">
          {!isTerminal && <DocIcon name="messageSquare" size={14} class="tint-foreground/80" />}
          <Text class="text-sm font-semibold text-foreground">Comments</Text>
          {props.openCount > 0 && (
            <Badge variant="secondary">
              <Text class="text-xs">{String(props.openCount)}</Text>
            </Badge>
          )}
        </View>

        <Button
          size="xs"
          variant="ghost"
          icon={isTerminal ? undefined : "x"}
          iconOnly={!isTerminal}
          onPress={props.onClose}
          tooltip="Close comments"
          accessibilityLabel="Close comments"
          class="terminal:px-0"
        >
          {isTerminal ? <Text class="text-xs">×</Text> : undefined}
        </Button>
      </View>

      {/* Open / Resolved filter tabs */}
      <View class="px-4 py-2 border-b border-border/70 flex-row items-center gap-1.5 terminal:px-2 terminal:py-0 terminal:gap-1">
        <Button
          size="xs"
          variant={props.filter === "open" ? "secondary" : "ghost"}
          onPress={() => props.onFilterChange("open")}
          testID="comments-filter-open"
        >
          <Text class="text-xs">{`Open (${props.openCount})`}</Text>
        </Button>

        <Button
          size="xs"
          variant={props.filter === "resolved" ? "secondary" : "ghost"}
          onPress={() => props.onFilterChange("resolved")}
          testID="comments-filter-resolved"
        >
          <Text class="text-xs">{`Resolved (${props.resolvedCount})`}</Text>
        </Button>
      </View>

      {/* Scrollable body: draft anchored comment + comment cards */}
      <Scroll class="flex-1 min-h-0">
        <View class="p-3 gap-3">
        {props.draftAnchor && (
          <View
            class="rounded-xl border border-amber-500/40 bg-amber-500/5 p-3 gap-2.5"
            testID="comment-draft-card"
          >
            <View class="gap-1">
              <Text class="text-xs font-medium text-amber-600">New comment on selection</Text>
              <View class="border-l-2 border-amber-500/70 pl-2.5 py-0.5">
                <Text class="text-sm italic text-foreground/90 line-clamp-3">
                  {`"${props.draftAnchor.quote}"`}
                </Text>
              </View>
            </View>

            <CommentComposer
              placeholder="Add a comment or @mention an agent..."
              submitLabel="Comment"
              disabled={props.disabled}
              autoFocus
              currentUserId={props.currentUserId}
              listUsers={props.listUsers}
              onSubmit={(body, mentionIds) =>
                props.onCreateComment(props.draftAnchor!, body, mentionIds)
              }
              onCancel={props.onCancelDraft}
              testIDPrefix="draft-comment"
            />
          </View>
        )}

        {props.comments.length === 0 && !props.draftAnchor ? (
          <View class="px-4 py-8 items-center gap-2" testID="comments-empty-state">
            <DocIcon name="messageSquarePlus" size={24} class="tint-muted-foreground/60" />
            <Text class="text-sm font-semibold text-foreground text-center">
              {props.filter === "open" ? "No open comments" : "No resolved comments"}
            </Text>
            <Text class="text-sm text-muted-foreground text-center leading-relaxed">
              {props.filter === "open"
                ? "Select any text in the document and click Comment to start an anchored thread or @mention an agent."
                : "Resolved comment threads will appear here and can be reopened anytime."}
            </Text>
          </View>
        ) : (
          props.comments.map((comment) => {
            const isSelected = props.activeCommentId === comment.id;
            const isAnchored = props.resolvedRanges.has(comment.id);
            const statuses = props.agentStatusesByComment(comment.id);
            const isResolved = comment.status === "resolved";

            return (
              <View
                role="button"
                onPress={() => props.onSelectComment(comment.id)}
                class={
                  isSelected
                    ? "rounded-xl border border-amber-500/60 bg-background p-3 gap-2.5 shadow-sm"
                    : "rounded-xl border border-border bg-background/70 hover:bg-background p-3 gap-2.5 transition-colors"
                }
                testID={`comment-card-${comment.id}`}
              >
                {/* Anchored quote header + resolve/reopen action */}
                <View class="flex-row items-start justify-between gap-2">
                  <View class="flex-1 min-w-0 border-l-2 border-amber-500/70 pl-2.5 py-0.5 gap-0.5">
                    <Text class="text-sm italic text-muted-foreground line-clamp-2">
                      {comment.anchor?.quote ? `"${comment.anchor.quote}"` : "(no excerpt)"}
                    </Text>

                    {!isAnchored && !isResolved && (
                      <Text class="text-xs text-muted-foreground/70">
                        Original text changed or removed
                      </Text>
                    )}
                  </View>

                  {!props.disabled &&
                    (isResolved ? (
                      <Button
                        size="xs"
                        variant="ghost"
                        iconOnly
                        onPress={() => void props.onReopen(comment.id)}
                        tooltip="Reopen comment"
                        accessibilityLabel="Reopen comment"
                        class="size-6 shrink-0"
                        testID={`comment-reopen-${comment.id}`}
                      >
                        <DocIcon name="rotateCcw" size={13} class="tint-muted-foreground" />
                      </Button>
                    ) : (
                      <Button
                        size="xs"
                        variant="ghost"
                        iconOnly
                        onPress={() => void props.onResolve(comment.id)}
                        tooltip="Resolve comment"
                        accessibilityLabel="Resolve comment"
                        class="size-6 shrink-0"
                        testID={`comment-resolve-${comment.id}`}
                      >
                        <DocIcon name="checkCircle" size={14} class="tint-muted-foreground" />
                      </Button>
                    ))}
                </View>

                {/* Root comment entry */}
                <CommentEntry
                  comment={comment}
                  users={props.users}
                  currentUserId={props.currentUserId}
                  disabled={props.disabled}
                  onEdit={props.onEdit}
                  onDelete={props.onDelete}
                />

                {/* Subscribed agents badge bar */}
                {comment.subscribed_agent_ids.length > 0 && (
                  <View class="flex-row items-center flex-wrap gap-1 rounded-lg bg-primary/5 border border-primary/15 px-2 py-1">
                    <DocIcon name="sparkles" size={11} class="tint-primary" />
                    <Text class="text-xs text-muted-foreground">Auto-prompting</Text>
                    {comment.subscribed_agent_ids.map((agentId) => (
                      <Text class="text-xs font-medium text-primary">
                        @{props.users[agentId]?.displayName ?? agentId}
                      </Text>
                    ))}
                  </View>
                )}

                {/* Live agent statuses */}
                {statuses.length > 0 && (
                  <View class="gap-1.5">
                    {statuses.map((status) => {
                      const agentName = props.users[status.agent_id]?.displayName ?? status.agent_id;
                      const active = status.state === "thinking" || status.state === "working";

                      if (status.state === "error") {
                        return (
                          <Alert variant="destructive" icon="triangle-alert">
                            <AlertDescription>
                              {agentName}: {status.summary || "Encountered an error"}
                              {status.detail ? ` — ${status.detail}` : ""}
                            </AlertDescription>
                          </Alert>
                        );
                      }

                      return (
                        <View class="flex-row items-start gap-2 rounded-lg border border-primary/25 bg-primary/5 px-2.5 py-2">
                          <View class="pt-0.5">
                            {status.state === "done" ? (
                              <Icon name="circle-check" size="xs" />
                            ) : (
                              <Spinner size="xs" />
                            )}
                          </View>

                          <View class="flex-1 min-w-0 gap-0.5">
                            <View class="flex-row items-center gap-1.5">
                              <Text class="text-xs font-semibold text-foreground">
                                {agentName}
                              </Text>
                              <Text class="text-xs text-primary font-medium">{status.state}</Text>
                            </View>

                            {status.summary.length > 0 &&
                              (active ? (
                                <Shimmer class="text-xs">{status.summary}</Shimmer>
                              ) : (
                                <Text class="text-xs text-muted-foreground">{status.summary}</Text>
                              ))}

                            {status.detail && (
                              <Text class="text-xs text-muted-foreground/80">{status.detail}</Text>
                            )}
                          </View>
                        </View>
                      );
                    })}
                  </View>
                )}

                {/* Expanded replies + reply composer */}
                {isSelected ? (
                  <View class="gap-2.5 pt-1">
                    <Separator />

                    {props.repliesLoading ? (
                      <View class="flex-row items-center gap-2 py-1">
                        <Spinner size="xs" />
                        <Text class="text-xs text-muted-foreground">Loading replies...</Text>
                      </View>
                    ) : (
                      props.activeReplies.length > 0 && (
                        <View class="gap-2.5">
                          {props.activeReplies.map((reply) => (
                            <CommentEntry
                              comment={reply}
                              users={props.users}
                              currentUserId={props.currentUserId}
                              disabled={props.disabled}
                              onEdit={props.onEdit}
                              onDelete={props.onDelete}
                            />
                          ))}
                        </View>
                      )
                    )}

                    {!isResolved && (
                      <CommentComposer
                        placeholder="Reply or @mention an agent..."
                        submitLabel="Reply"
                        disabled={props.disabled}
                        inThread
                        currentUserId={props.currentUserId}
                        listUsers={props.listUsers}
                        onSubmit={(body, mentionIds) => props.onReply(comment.id, body, mentionIds)}
                        testIDPrefix="reply-comment"
                      />
                    )}
                  </View>
                ) : (
                  <View class="flex-row items-center justify-between pt-0.5">
                    <Text class="text-xs text-muted-foreground">
                      {comment.reply_count === 0
                        ? isResolved
                          ? "Resolved · View thread"
                          : "Reply"
                        : comment.reply_count === 1
                          ? "1 reply"
                          : `${comment.reply_count} replies`}
                    </Text>

                    {isResolved && (
                      <Badge variant="secondary">
                        <Text class="text-xs">Resolved</Text>
                      </Badge>
                    )}
                  </View>
                )}
              </View>
            );
          })
        )}
        </View>
      </Scroll>
    </View>
  );
}
