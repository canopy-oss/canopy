import { computed, platform, signal, Text, View } from "nsh";
import {
  EmojiPicker,
  type MarkdownExtension,
  TextView,
  type TextViewCustomNode,
} from "nsh/base";
import {
  Avatar,
  AvatarGroup,
  Badge,
  Button,
  ContextMenu,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Popover,
  Spinner,
  Textarea,
} from "nsh-longbridge";
import type { UserProfile } from "@canopy/plugin-sdk/client";
import { formatRelativeTime, formatTime } from "../chat";
import type { AgentStatus, ChatMessage } from "../service";

const QUICK_REACTIONS = ["👍", "❤️", "🎉", "👀", "🚀"];

const MENTION_EXTENSIONS: MarkdownExtension[] = [
  {
    name: "mention",
    pattern: "@\\[(?P<bracket>[^\\]]+)\\]|@(?P<handle>[A-Za-z0-9_.-]+)",
  },
];

export interface MessageRowProps {
  message: ChatMessage;
  grouped: boolean;
  users: Record<string, UserProfile>;
  currentUserId: string | null;
  disabled: boolean;
  inThread?: boolean;
  agentStatuses?: readonly AgentStatus[];
  onOpenThread?: (message: ChatMessage) => void;
  onEdit: (message: ChatMessage, nextBody: string) => Promise<void>;
  onDelete: (message: ChatMessage) => Promise<void>;
  onToggleReaction: (message: ChatMessage, emoji: string) => Promise<void>;
}

function renderCustomNode(node: TextViewCustomNode) {
  if (node.name === "mention") {
    const label = node.attributes?.bracket ?? node.attributes?.handle ?? node.text ?? "";

    return (
      <Text class="bg-primary/15 text-primary rounded px-1 font-medium">
        @{label}
      </Text>
    );
  }

  return <Text>{node.text ?? ""}</Text>;
}

export function MessageRow(props: MessageRowProps) {
  const editing = signal(false);
  const draft = signal("");
  const saving = signal(false);
  const hovered = signal(false);
  const pickerOpen = signal(false);
  const menuOpen = signal(false);

  const author = () => props.users[props.message.author_id] ?? null;
  const authorName = () => author()?.displayName ?? props.message.author_id;
  const isAgent = () => props.message.author_kind === "agent" || author()?.kind === "agent";
  const isAuthor = () => props.currentUserId !== null && props.currentUserId === props.message.author_id;

  const showHoverToolbar = computed(
    () => platform.desktop && !editing() && (hovered() || pickerOpen()),
  );

  const reactionEntries = () =>
    Object.entries(props.message.reactions).filter(([, ids]) => ids.length > 0);

  const activeStatuses = () => props.agentStatuses ?? [];

  const hasThreadSummary = () =>
    !props.inThread &&
    (props.message.reply_count > 0 ||
      props.message.subscribed_agent_ids.length > 0 ||
      activeStatuses().length > 0);

  const startEditing = () => {
    menuOpen.set(false);
    draft.set(props.message.body);
    editing.set(true);
  };

  const cancelEditing = () => {
    editing.set(false);
    draft.set("");
  };

  const commitEdit = async () => {
    const next = draft().trim();

    if (!next || saving() || props.disabled) {
      return;
    }

    if (next === props.message.body) {
      cancelEditing();
      return;
    }

    saving.set(true);

    try {
      await props.onEdit(props.message, next);
      editing.set(false);
    } finally {
      saving.set(false);
    }
  };

  const pickReaction = (emoji: string) => {
    pickerOpen.set(false);
    menuOpen.set(false);
    void props.onToggleReaction(props.message, emoji);
  };

  const rowContent = (
    <View
      class={`relative flex-row items-start gap-3 px-4 hover:bg-muted/35 ${
        props.grouped ? "py-0.5" : "pt-2.5 pb-1"
      }`}
      onMouseEnter={() => hovered.set(true)}
      onMouseLeave={() => hovered.set(false)}
    >
      <View class="w-9 shrink-0 items-center pt-0.5">
        {props.grouped ? (
          <Text class="text-[11px] text-muted-foreground/70">
            {formatTime(props.message.created_at)}
          </Text>
        ) : (
          <Avatar
            size="md"
            name={authorName()}
            fallbackClass={isAgent() ? "bg-primary/15 text-primary" : undefined}
          />
        )}
      </View>

      <View class="flex-1 min-w-0 gap-1">
        {!props.grouped && (
          <View class="flex-row items-center gap-2 flex-wrap min-w-0">
            <Text class="text-sm font-semibold text-foreground">{authorName()}</Text>

            {isAgent() && <Badge variant="secondary">Agent</Badge>}

            <Text class="text-xs text-muted-foreground">
              {formatTime(props.message.created_at)}
            </Text>

            {props.message.edited_at !== null && (
              <Text class="text-xs text-muted-foreground/80">(edited)</Text>
            )}
          </View>
        )}

        {editing() ? (
          <View class="gap-2 rounded-md border border-border bg-card p-2">
            <Textarea
              value={draft()}
              variant="unstyled"
              size="sm"
              submitBehavior="submit"
              disabled={saving() || props.disabled}
              onChange={({ value }) => draft.set(value)}
              onSubmit={() => void commitEdit()}
              accessibilityLabel="Edit message"
              class="max-h-40"
            />

            <View class="flex-row items-center justify-end gap-2">
              <Button variant="ghost" size="xs" disabled={saving()} onPress={cancelEditing}>
                Cancel
              </Button>
              <Button
                size="xs"
                loading={saving()}
                disabled={!draft().trim() || props.disabled}
                onPress={() => void commitEdit()}
              >
                Save
              </Button>
            </View>
          </View>
        ) : (
          <View class="min-w-0">
            <TextView
              markdown={props.message.body}
              options={{ preserveLineBreaks: true, html: false }}
              extensions={MENTION_EXTENSIONS}
              renderCustom={renderCustomNode}
              codeBlockActions={[{ id: "copy" }]}
              selectable
              class="text-sm text-foreground"
            />

            {props.grouped && props.message.edited_at !== null && (
              <Text class="text-xs text-muted-foreground/80">(edited)</Text>
            )}
          </View>
        )}

        {reactionEntries().length > 0 && (
          <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
            {reactionEntries().map(([emoji, userIds]) => {
              const reacted = props.currentUserId !== null && userIds.includes(props.currentUserId);

              return (
                <Button
                  variant={reacted ? "secondary" : "outline"}
                  size="xs"
                  disabled={props.disabled}
                  onPress={() => void props.onToggleReaction(props.message, emoji)}
                  class={reacted ? "border border-primary/50 px-2" : "px-2"}
                  accessibilityLabel={`Toggle ${emoji} reaction (${userIds.length})`}
                >
                  {emoji} {userIds.length}
                </Button>
              );
            })}
          </View>
        )}

        {hasThreadSummary() && props.onOpenThread && (
          <View class="pt-1">
            <Button
              variant="ghost"
              size="xs"
              onPress={() => props.onOpenThread!(props.message)}
              class="h-auto py-1.5 px-2.5 justify-start rounded-md border border-border/70 bg-card/60"
            >
              <View class="flex-row items-center gap-2 flex-wrap">
                {props.message.reply_author_ids.length > 0 && (
                  <AvatarGroup size="xs" limit={3}>
                    {props.message.reply_author_ids.map((uid) => (
                      <Avatar
                        size="xs"
                        name={props.users[uid]?.displayName ?? uid}
                      />
                    ))}
                  </AvatarGroup>
                )}

                <Text class="text-xs font-medium text-primary">
                  {props.message.reply_count === 0
                    ? "Open thread"
                    : props.message.reply_count === 1
                      ? "1 reply"
                      : `${props.message.reply_count} replies`}
                </Text>

                {props.message.last_reply_at !== null && (
                  <Text class="text-xs text-muted-foreground">
                    {formatRelativeTime(props.message.last_reply_at)}
                  </Text>
                )}

                {activeStatuses().map((status) => {
                  const agentName = props.users[status.agent_id]?.displayName ?? status.agent_id;

                  return (
                    <View class="flex-row items-center gap-1.5">
                      {(status.state === "thinking" || status.state === "working") && (
                        <Spinner size="xs" />
                      )}
                      <Text class="text-xs text-muted-foreground">
                        {agentName}: {status.summary || status.state}
                      </Text>
                    </View>
                  );
                })}
              </View>
            </Button>
          </View>
        )}
      </View>

      {showHoverToolbar() && (
        <View class="absolute right-4 top-1 flex-row items-center gap-0.5 rounded-lg border border-border bg-card px-1 py-0.5 shadow-sm">
          <Popover
            open={pickerOpen()}
            onOpenChange={({ open }) => pickerOpen.set(open)}
            placement="bottom"
            align="end"
            class="w-72 p-2 gap-2"
            trigger={
              <Button
                variant="ghost"
                size="xs"
                disabled={props.disabled}
                accessibilityLabel="Add reaction"
              >
                +☺
              </Button>
            }
          >
            <View class="flex-row items-center gap-1 pb-1 border-b border-border">
              {QUICK_REACTIONS.map((emoji) => (
                <Button
                  variant="ghost"
                  size="xs"
                  onPress={() => pickReaction(emoji)}
                  accessibilityLabel={`React with ${emoji}`}
                >
                  {emoji}
                </Button>
              ))}
            </View>

            <EmojiPicker
              columns={8}
              placeholder="Search emoji..."
              class="h-56"
              onSelect={({ emoji }) => pickReaction(emoji)}
              onCancel={() => pickerOpen.set(false)}
            />
          </Popover>

          {!props.inThread && props.onOpenThread && (
            <Button
              variant="ghost"
              size="xs"
              disabled={props.disabled}
              onPress={() => props.onOpenThread!(props.message)}
              accessibilityLabel="Reply in thread"
            >
              Reply
            </Button>
          )}

          {isAuthor() && (
            <Button
              variant="ghost"
              size="xs"
              disabled={props.disabled}
              onPress={startEditing}
              accessibilityLabel="Edit message"
            >
              Edit
            </Button>
          )}

          {isAuthor() && (
            <Button
              variant="ghost"
              size="xs"
              icon="trash-2"
              iconOnly
              disabled={props.disabled}
              onPress={() => void props.onDelete(props.message)}
              accessibilityLabel="Delete message"
            />
          )}
        </View>
      )}
    </View>
  );

  return (
    <ContextMenu
      open={menuOpen()}
      onOpenChange={({ open }) => menuOpen.set(open)}
      disabled={props.disabled || editing()}
      trigger={rowContent}
    >
      <View class="flex-row items-center justify-around gap-1 px-2 py-1.5">
        {QUICK_REACTIONS.map((emoji) => (
          <Button
            variant="ghost"
            size="sm"
            onPress={() => pickReaction(emoji)}
            accessibilityLabel={`React with ${emoji}`}
          >
            {emoji}
          </Button>
        ))}
      </View>

      <DropdownMenuSeparator />

      {!props.inThread && props.onOpenThread && (
        <DropdownMenuItem
          onSelect={() => {
            menuOpen.set(false);
            props.onOpenThread!(props.message);
          }}
        >
          Reply in thread
        </DropdownMenuItem>
      )}

      {isAuthor() && (
        <DropdownMenuItem onSelect={startEditing}>
          Edit message
        </DropdownMenuItem>
      )}

      {isAuthor() && (
        <DropdownMenuItem
          icon="trash-2"
          variant="destructive"
          onSelect={() => {
            menuOpen.set(false);
            void props.onDelete(props.message);
          }}
        >
          Delete message
        </DropdownMenuItem>
      )}
    </ContextMenu>
  );
}
