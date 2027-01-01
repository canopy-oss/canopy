import { computed, effect, platform, signal, Text, View } from "nsh";
import {
  EmojiPicker,
  type MarkdownExtension,
  TextView,
  type TextViewCustomNode,
} from "nsh/base";
import {
  Avatar,
  AvatarBadge,
  AvatarGroup,
  Badge,
  Button,
  ButtonGroup,
  ContextMenu,
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DropdownMenuItem,
  DropdownMenuSeparator,
  HoverCard,
  Popover,
  Shimmer,
  Spinner,
  Textarea,
} from "nsh-longbridge";
import { PluginSurface, type UserProfile } from "@canopy-oss/plugin-sdk/client";
import { formatRelativeTime, formatTime } from "../chat";
import { ChatIcon } from "../icons";
import type { AgentStatus, ChatMessage, PluginMessageContent } from "../service";

const DEFAULT_INLINE_PLUGIN_HEIGHT = 320;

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
      <Text class="bg-primary/15 text-primary rounded px-1 py-0.5 font-medium">
        @{label}
      </Text>
    );
  }

  return <Text>{node.text ?? ""}</Text>;
}

function InlinePluginCard(props: { plugin: PluginMessageContent["plugin"] }) {
  const expanded = signal(false);
  let boundInstanceId = props.plugin.instance_id;

  effect(() => {
    const nextId = props.plugin.instance_id;

    if (nextId !== boundInstanceId) {
      boundInstanceId = nextId;
      expanded.set(false);
    }
  });
  const isTerminal = platform.idiom === "terminal";
  const height = () => props.plugin.height ?? DEFAULT_INLINE_PLUGIN_HEIGHT;
  const showPackageName = () => props.plugin.title !== props.plugin.name;

  return (
    <View class="mt-1.5 rounded-xl border border-border bg-card overflow-hidden terminal:mt-0">
      <View class="flex-row items-center justify-between gap-2 px-3 py-2 border-b border-border/80 bg-muted/40 terminal:px-2 terminal:py-0 terminal:gap-1">
        <View class="flex-row items-center gap-2 min-w-0 flex-1 overflow-hidden terminal:gap-1">
          {!isTerminal && <ChatIcon name="blocks" size={14} class="tint-primary" />}
          <Text class="text-xs font-semibold text-foreground truncate shrink-0 max-w-[70%]">
            {props.plugin.title}
          </Text>
          {showPackageName() && (
            <Text class="text-xs text-muted-foreground truncate min-w-0 flex-1">
              {props.plugin.name}
            </Text>
          )}
        </View>

        <Button
          variant="ghost"
          size="xs"
          iconOnly={!isTerminal}
          onPress={() => expanded.set(true)}
          tooltip="Expand plugin"
          accessibilityLabel="Expand plugin"
          class="size-6 shrink-0 text-muted-foreground hover:text-foreground terminal:size-auto terminal:px-0"
        >
          {isTerminal ? (
            <Text class="text-xs text-muted-foreground">⤢</Text>
          ) : (
            <ChatIcon name="maximize2" size={13} class="tint-foreground/80" />
          )}
        </Button>
      </View>

      {expanded() ? (
        <View
          class="w-full items-center justify-center gap-2 bg-muted/20 px-4"
          style={{ height: height() }}
        >
          <Text class="text-xs text-muted-foreground">Open in expanded view</Text>
          <Button variant="outline" size="xs" onPress={() => expanded.set(false)}>
            Restore inline
          </Button>
        </View>
      ) : (
        <View class="w-full bg-card" style={{ height: height() }}>
          <PluginSurface
            instanceId={props.plugin.instance_id}
            name={props.plugin.name}
            class="flex-1"
          />
        </View>
      )}

      <Dialog open={expanded()} onOpenChange={({ open }) => expanded.set(open)}>
        <DialogContent class="max-w-4xl w-full p-0 gap-0 overflow-hidden">
          <DialogHeader class="px-5 py-3.5 border-b border-border bg-card/40">
            <View class="flex-row items-center gap-2 min-w-0 pr-8">
              <ChatIcon name="blocks" size={15} class="tint-primary" />
              <DialogTitle class="truncate">{props.plugin.title}</DialogTitle>
              {showPackageName() && (
                <Badge variant="outline" class="shrink-0">
                  {props.plugin.name}
                </Badge>
              )}
            </View>
          </DialogHeader>

          <View class="w-full h-[70vh] min-h-96 bg-card">
            {expanded() && (
              <PluginSurface
                instanceId={props.plugin.instance_id}
                name={props.plugin.name}
                class="flex-1"
              />
            )}
          </View>
        </DialogContent>
      </Dialog>
    </View>
  );
}

export function MessageRow(props: MessageRowProps) {
  const editing = signal(false);
  const draft = signal("");
  const saving = signal(false);
  const hovered = signal(false);
  const pickerOpen = signal(false);
  const inlinePickerOpen = signal(false);
  const menuOpen = signal(false);
  let boundMessageId = props.message.id;

  effect(() => {
    const nextId = props.message.id;

    if (nextId !== boundMessageId) {
      boundMessageId = nextId;
      editing.set(false);
      draft.set("");
      saving.set(false);
      hovered.set(false);
      pickerOpen.set(false);
      inlinePickerOpen.set(false);
      menuOpen.set(false);
    }
  });

  const isPlugin = () => props.message.content.type === "plugin";
  const editLabel = () => (isPlugin() ? "Edit caption" : "Edit message");

  const author = () => props.users[props.message.author_id] ?? null;
  const authorName = () => author()?.displayName ?? props.message.author_id;
  const authorEmail = () => author()?.email ?? null;
  const isAgent = () => props.message.author_kind === "agent" || author()?.kind === "agent";
  const isAuthor = () => props.currentUserId !== null && props.currentUserId === props.message.author_id;

  const isTerminal = platform.idiom === "terminal";

  const showHoverToolbar = computed(
    () => platform.desktop && !isTerminal && !editing() && (hovered() || pickerOpen()),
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

    if ((!isPlugin() && !next) || saving() || props.disabled) {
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
    inlinePickerOpen.set(false);
    menuOpen.set(false);
    void props.onToggleReaction(props.message, emoji);
  };

  const authorHoverContent = (
    <View class="flex-row items-start gap-3 p-1 w-60">
      <Avatar
        size="lg"
        name={authorName()}
        fallbackClass={isAgent() ? "bg-primary/15 text-primary" : undefined}
      >
        {isAgent() && <AvatarBadge class="bg-primary" />}
      </Avatar>

      <View class="flex-1 min-w-0 gap-1">
        <View class="flex-row items-center gap-1.5 flex-wrap">
          <Text class="text-sm font-semibold text-foreground">{authorName()}</Text>
          {isAgent() && <Badge variant="secondary">Agent</Badge>}
        </View>

        {authorEmail() && (
          <Text class="text-xs text-muted-foreground truncate">{authorEmail()}</Text>
        )}

        <Text class="text-xs text-muted-foreground">
          {isAgent()
            ? "AI collaborator — @mention to start or join a thread."
            : "Workspace member"}
        </Text>
      </View>
    </View>
  );

  const rowContent = (
    <View
      class={`group relative flex-row items-start gap-3 px-5 transition-colors duration-100 hover:bg-muted/30 terminal:px-2 terminal:gap-0 ${
        props.grouped ? "py-0.5 terminal:py-0" : "pt-3 pb-1 terminal:pt-3 terminal:pb-0"
      }`}
      onMouseEnter={() => hovered.set(true)}
      onMouseLeave={() => hovered.set(false)}
    >
      {!isTerminal && (
        <View class="w-11 shrink-0 items-center pt-0.5">
          {props.grouped ? (
            <Text class="text-xs font-mono tabular-nums text-muted-foreground/70 opacity-0 group-hover:opacity-100 transition-opacity pt-0.5">
              {formatTime(props.message.created_at)}
            </Text>
          ) : (
            <HoverCard
              openDelay={450}
              closeDelay={200}
              placement="right"
              align="start"
              trigger={
                <Avatar
                  size="lg"
                  name={authorName()}
                  fallbackClass={isAgent() ? "bg-primary/15 text-primary" : undefined}
                >
                  {isAgent() && <AvatarBadge class="bg-primary" />}
                </Avatar>
              }
            >
              {authorHoverContent}
            </HoverCard>
          )}
        </View>
      )}

      <View class="flex-1 min-w-0 gap-1 terminal:gap-0">
        {!props.grouped && (
          <View class="flex-row items-baseline gap-2 flex-wrap min-w-0 terminal:gap-1">
            <HoverCard
              openDelay={450}
              closeDelay={200}
              placement="top"
              align="start"
              trigger={
                <Text class="text-sm font-semibold text-foreground hover:underline">
                  {authorName()}
                </Text>
              }
            >
              {authorHoverContent}
            </HoverCard>

            {isAgent() && (
              <View class="flex-row items-center gap-1 rounded-full bg-primary/12 border border-primary/25 px-2 py-0.5 terminal:px-1 terminal:py-0 terminal:border-0">
                {!isTerminal && <ChatIcon name="sparkles" size={11} class="tint-primary" />}
                <Text class="text-xs font-medium text-primary leading-none">
                  {isTerminal ? "[✦ Agent]" : "Agent"}
                </Text>
              </View>
            )}

            <Text class="text-xs text-muted-foreground/80 tabular-nums">
              {formatTime(props.message.created_at)}
            </Text>

            {props.message.edited_at !== null && (
              <Text class="text-xs text-muted-foreground/70">(edited)</Text>
            )}
          </View>
        )}

        {editing() ? (
          <View class="gap-2 rounded-xl border border-ring/50 bg-card p-2.5 shadow-sm">
            <Textarea
              value={draft()}
              variant="unstyled"
              size="sm"
              submitBehavior="submit"
              disabled={saving() || props.disabled}
              placeholder={isPlugin() ? "Add a caption (or leave blank to clear)..." : undefined}
              onChange={({ value }) => draft.set(value)}
              onSubmit={() => void commitEdit()}
              accessibilityLabel={editLabel()}
              class="max-h-40"
            />

            <View class="flex-row items-center justify-end gap-2 pt-1 border-t border-border/60">
              <Button variant="ghost" size="xs" disabled={saving()} onPress={cancelEditing}>
                Cancel
              </Button>
              <Button
                size="xs"
                loading={saving()}
                disabled={(!isPlugin() && !draft().trim()) || props.disabled}
                onPress={() => void commitEdit()}
              >
                Save changes
              </Button>
            </View>
          </View>
        ) : (
          props.message.body.length > 0 && (
            <View class="min-w-0">
              <TextView
                markdown={props.message.body}
                options={{ preserveLineBreaks: true, html: false }}
                extensions={MENTION_EXTENSIONS}
                renderCustom={renderCustomNode}
                codeBlockActions={[{ id: "copy" }]}
                selectable
                class="text-sm leading-relaxed text-foreground/95"
              />

              {props.grouped && props.message.edited_at !== null && (
                <Text class="text-xs text-muted-foreground/70">(edited)</Text>
              )}
            </View>
          )
        )}

        {props.message.content.type === "plugin" && (
          <InlinePluginCard plugin={props.message.content.plugin} />
        )}

        {!editing() &&
          props.message.body.length === 0 &&
          props.grouped &&
          props.message.edited_at !== null && (
            <Text class="text-xs text-muted-foreground/70">(edited)</Text>
          )}

        {reactionEntries().length > 0 && (
          <View class="flex-row flex-wrap items-center gap-1.5 pt-1 terminal:pt-0 terminal:gap-1">
            {reactionEntries().map(([emoji, userIds]) => {
              const reacted = props.currentUserId !== null && userIds.includes(props.currentUserId);

              return (
                <View
                  role="button"
                  accessibilityLabel={`Toggle ${emoji} reaction (${userIds.length})`}
                  accessibilityState={{ selected: reacted }}
                  onPress={() => {
                    if (!props.disabled) {
                      void props.onToggleReaction(props.message, emoji);
                    }
                  }}
                  class={`h-7 flex-row items-center gap-1.5 rounded-lg px-2.5 border transition-colors duration-100 terminal:h-auto terminal:px-1 terminal:gap-1 ${
                    reacted
                      ? "bg-primary/12 border-primary/45 text-primary"
                      : "bg-card/80 border-border hover:border-foreground/25 hover:bg-accent/50"
                  }`}
                >
                  <Text class="text-[13px] leading-none">{emoji}</Text>
                  <Text
                    class={`text-xs font-semibold tabular-nums ${
                      reacted ? "text-primary" : "text-muted-foreground"
                    }`}
                  >
                    {String(userIds.length)}
                  </Text>
                </View>
              );
            })}

            {platform.desktop && !isTerminal && !props.disabled && (
              <Popover
                open={inlinePickerOpen()}
                onOpenChange={({ open }) => inlinePickerOpen.set(open)}
                placement="bottom"
                align="start"
                class="w-72 p-2 gap-2"
                trigger={
                  <View
                    role="button"
                    accessibilityLabel="Add reaction"
                    class="h-6 w-6 rounded-full border border-transparent hover:border-border hover:bg-accent/60 items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity"
                  >
                    <ChatIcon name="smilePlus" size={13} class="tint-muted-foreground" />
                  </View>
                }
              >
                <View class="flex-row items-center justify-around gap-1 pb-1.5 border-b border-border">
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
                  onCancel={() => inlinePickerOpen.set(false)}
                />
              </Popover>
            )}
          </View>
        )}

        {hasThreadSummary() && props.onOpenThread && (
          <View class="pt-1.5 terminal:pt-0">
            <View
              role="button"
              accessibilityLabel="Open thread"
              onPress={() => props.onOpenThread!(props.message)}
              class="flex-row items-center gap-2.5 self-start max-w-full rounded-lg border border-transparent hover:border-border hover:bg-card/80 px-2 py-1.5 -ml-2 transition-colors duration-150 terminal:px-0 terminal:py-0 terminal:ml-0 terminal:gap-1"
            >
              {!isTerminal && props.message.reply_author_ids.length > 0 && (
                <AvatarGroup size="sm" limit={3}>
                  {props.message.reply_author_ids.map((uid) => (
                    <Avatar
                      size="sm"
                      name={props.users[uid]?.displayName ?? uid}
                      fallbackClass={
                        props.users[uid]?.kind === "agent"
                          ? "bg-primary/15 text-primary"
                          : undefined
                      }
                    />
                  ))}
                </AvatarGroup>
              )}

              <Text class="text-xs font-semibold text-primary">
                {props.message.reply_count === 0
                  ? "View thread"
                  : props.message.reply_count === 1
                    ? "1 reply"
                    : `${props.message.reply_count} replies`}
              </Text>

              {props.message.last_reply_at !== null && (
                <Text class="text-xs text-muted-foreground">
                  Last reply {formatRelativeTime(props.message.last_reply_at)}
                </Text>
              )}

              {activeStatuses().map((status) => {
                const agentName = props.users[status.agent_id]?.displayName ?? status.agent_id;
                const label = `${agentName}: ${status.summary || status.state}`;

                return (
                  <View class="flex-row items-center gap-1.5 pl-1 border-l border-border">
                    {(status.state === "thinking" || status.state === "working") && (
                      <Spinner size="xs" />
                    )}
                    {status.state === "thinking" || status.state === "working" ? (
                      <Shimmer class="text-xs">{label}</Shimmer>
                    ) : (
                      <Text class="text-xs text-muted-foreground">{label}</Text>
                    )}
                  </View>
                );
              })}

              <ChatIcon
                name="chevronRight"
                size={13}
                class="tint-muted-foreground opacity-0 group-hover:opacity-100 transition-opacity ml-0.5"
              />
            </View>
          </View>
        )}
      </View>

      {showHoverToolbar() && (
        <View class="absolute right-5 -top-2.5 z-10 rounded-lg border border-border bg-popover p-0.5 shadow-md">
          <ButtonGroup>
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
                  iconOnly
                  disabled={props.disabled}
                  tooltip="Add reaction"
                  accessibilityLabel="Add reaction"
                  class="size-7"
                >
                  <ChatIcon name="smilePlus" size={14} class="tint-foreground" />
                </Button>
              }
            >
              <View class="flex-row items-center justify-around gap-1 pb-1.5 border-b border-border">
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
                iconOnly
                disabled={props.disabled}
                onPress={() => props.onOpenThread!(props.message)}
                tooltip="Reply in thread"
                accessibilityLabel="Reply in thread"
                class="size-7"
              >
                <ChatIcon name="messageSquare" size={14} class="tint-foreground" />
              </Button>
            )}

            {isAuthor() && (
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                disabled={props.disabled}
                onPress={startEditing}
                tooltip={editLabel()}
                accessibilityLabel={editLabel()}
                class="size-7"
              >
                <ChatIcon name="pencil" size={13} class="tint-foreground" />
              </Button>
            )}

            {isAuthor() && (
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                disabled={props.disabled}
                onPress={() => void props.onDelete(props.message)}
                tooltip="Delete message"
                accessibilityLabel="Delete message"
                class="size-7 hover:bg-destructive/15"
              >
                <ChatIcon name="trash2" size={13} class="tint-destructive" />
              </Button>
            )}
          </ButtonGroup>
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
          {editLabel()}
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
