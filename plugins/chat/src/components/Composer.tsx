import { platform, resource, signal, Text, View } from "nsh";
import { EmojiPicker } from "nsh/base";
import {
  Avatar,
  AvatarBadge,
  Button,
  Popover,
  Spinner,
  Textarea,
  type TextareaRef,
} from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy-oss/plugin-sdk/client";
import {
  applyMentionSelection,
  collectMentionIds,
  filterMentionCandidates,
  findActiveMention,
  formatError,
} from "../chat";
import { ChatIcon } from "../icons";
import type { AllowedTabDescriptor, ChatMessageInput } from "../service";
import { PluginPickerDialog, type PluginPickerSubmission } from "./PluginPickerDialog";

export interface ComposerProps {
  placeholder: string;
  hint?: string;
  disabled: boolean;
  inThread?: boolean;
  currentUserId?: string | null;
  allowedPlugins: readonly AllowedTabDescriptor[];
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onSend: (message: ChatMessageInput, mentionIds: string[]) => Promise<void>;
}

export function Composer(props: ComposerProps) {
  const text = signal("");
  const caret = signal(0);
  const sending = signal(false);
  const emojiOpen = signal(false);
  const insertMenuOpen = signal(false);
  const pluginDialogOpen = signal(false);
  const pluginDialogError = signal<string | null>(null);
  const trackedMentions = signal<Map<string, string>>(new Map());
  let textareaRef: TextareaRef | null = null;
  let completingMention = false;

  const activeMention = () => findActiveMention(text(), caret());

  const suggestions = resource(
    () => {
      if (props.disabled) {
        return null;
      }

      const match = activeMention();

      return match ? match.query : null;
    },
    async (query) => {
      const trimmed = query.trim();
      const page = await props.listUsers(trimmed ? { query: trimmed, limit: 8 } : { limit: 8 });

      return { query, users: page.users };
    },
    { initialValue: { query: null as string | null, users: [] as UserProfile[] } },
  );

  const selectMention = (user: UserProfile) => {
    const result = applyMentionSelection(text(), caret(), user);
    const nextMap = new Map(trackedMentions());
    nextMap.set(result.token, user.id);

    trackedMentions.set(nextMap);
    text.set(result.text);
    caret.set(result.caret);

    queueMicrotask(() => {
      textareaRef?.focus();
      textareaRef?.setSelection(result.caret, result.caret);
    });
  };

  const insertEmoji = (emoji: string) => {
    const current = text();
    const pos = Math.min(Math.max(caret(), 0), current.length);
    const nextText = `${current.slice(0, pos)}${emoji}${current.slice(pos)}`;

    emojiOpen.set(false);
    text.set(nextText);
    caret.set(pos + emoji.length);
  };

  const submit = async () => {
    const body = text().trim();

    if (!body || sending() || props.disabled) {
      return;
    }

    const mentionIds = collectMentionIds(body, trackedMentions());
    sending.set(true);

    try {
      await props.onSend({ type: "text", body }, mentionIds);
      text.set("");
      caret.set(0);
      trackedMentions.set(new Map());
    } finally {
      sending.set(false);
    }
  };

  const handleTextareaSubmit = async () => {
    if (sending() || completingMention || props.disabled) {
      return;
    }

    const match = activeMention();

    if (match) {
      const current = suggestions();
      let matches: UserProfile[];

      if (current.query === match.query) {
        matches = filterMentionCandidates(current.users, "", props.currentUserId);
      } else {
        completingMention = true;

        try {
          const trimmed = match.query.trim();
          const page = await props.listUsers(trimmed ? { query: trimmed, limit: 8 } : { limit: 8 });
          matches = filterMentionCandidates(page.users, "", props.currentUserId);
        } catch {
          matches = [];
        } finally {
          completingMention = false;
        }

        const latest = activeMention();

        if (
          !latest ||
          latest.start !== match.start ||
          latest.end !== match.end ||
          latest.query !== match.query
        ) {
          return;
        }
      }

      if (matches.length > 0) {
        selectMention(matches[0]);
        return;
      }
    }

    await submit();
  };

  const openPluginDialog = () => {
    insertMenuOpen.set(false);
    pluginDialogError.set(null);
    pluginDialogOpen.set(true);
  };

  const submitPlugin = async (submission: PluginPickerSubmission) => {
    if (sending() || props.disabled) {
      return;
    }

    const mentionIds = collectMentionIds(submission.caption, trackedMentions());
    sending.set(true);
    pluginDialogError.set(null);

    try {
      await props.onSend(
        {
          type: "plugin",
          plugin_name: submission.plugin.name,
          ...(submission.name ? { title: submission.name } : {}),
          ...(Object.keys(submission.userConfig).length > 0
            ? { config: submission.userConfig }
            : {}),
          ...(submission.caption ? { body: submission.caption } : {}),
        },
        mentionIds,
      );

      text.set("");
      caret.set(0);
      trackedMentions.set(new Map());
      pluginDialogOpen.set(false);
    } catch (err: unknown) {
      pluginDialogError.set(formatError(err));
    } finally {
      sending.set(false);
    }
  };

  const mentionMatches = () => {
    const match = activeMention();

    if (!match) {
      return [];
    }

    const current = suggestions();

    if (current.query === match.query) {
      return filterMentionCandidates(current.users, "", props.currentUserId);
    }

    if (
      current.query !== null &&
      match.query.toLowerCase().startsWith(current.query.toLowerCase())
    ) {
      return filterMentionCandidates(current.users, match.query, props.currentUserId);
    }

    return [];
  };

  const isLoadingSuggestions = () => {
    const match = activeMention();

    if (!match) {
      return false;
    }

    return suggestions.loading() || suggestions().query !== match.query;
  };

  const hasText = () => text().trim().length > 0;
  const isTerminal = platform.idiom === "terminal";

  return (
    <View class="px-4 pb-4 pt-1 gap-2 terminal:px-2 terminal:pb-0 terminal:pt-0 terminal:gap-0">
      {activeMention() !== null && (
        <View class="rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg">
          <View class="flex-row items-center justify-between px-2.5 py-1.5">
            <Text class="text-xs font-medium uppercase tracking-wider text-muted-foreground">
              Mention
            </Text>

            {props.inThread && (
              <Text class="text-xs text-muted-foreground">
                Agents join this thread
              </Text>
            )}
          </View>

          {isLoadingSuggestions() && mentionMatches().length === 0 && (
            <View class="flex-row items-center gap-2 px-2.5 py-2">
              <Spinner size="xs" />
              <Text class="text-xs text-muted-foreground">Searching people & agents...</Text>
            </View>
          )}

          {!isLoadingSuggestions() && mentionMatches().length === 0 && (
            <Text class="text-xs text-muted-foreground px-2.5 py-2">No matching users</Text>
          )}

          {mentionMatches().map((user, index) => {
            const isAgent = user.kind === "agent";
            const isFirst = index === 0;

            return (
              <View
                role="button"
                onPress={() => selectMention(user)}
                class={
                  isFirst
                    ? "flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-accent transition-colors"
                    : "flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg hover:bg-accent transition-colors"
                }
              >
                <View class="flex-row items-center gap-2.5 min-w-0">
                  <Avatar
                    size="xs"
                    name={user.displayName}
                    fallbackClass={isAgent ? "bg-primary/15 text-primary" : undefined}
                  >
                    {isAgent && <AvatarBadge class="bg-primary" />}
                  </Avatar>
                  <Text class="text-sm font-medium text-foreground truncate">
                    {user.displayName}
                  </Text>
                  {user.email && (
                    <Text class="text-xs text-muted-foreground truncate">{user.email}</Text>
                  )}
                </View>

                {isAgent && (
                  <View class="flex-row items-center gap-1 rounded-full bg-primary/12 border border-primary/25 px-2 py-0.5 shrink-0">
                    <ChatIcon name="sparkles" size={11} class="tint-primary" />
                    <Text class="text-xs font-medium text-primary">
                      {props.inThread ? "Joins thread" : "Starts thread"}
                    </Text>
                  </View>
                )}
              </View>
            );
          })}
        </View>
      )}

      <View class="flex-row items-center gap-2 rounded-xl border border-border bg-muted/75 pl-2.5 pr-3 py-2 min-h-12 terminal:px-1 terminal:py-0 terminal:min-h-0 terminal:gap-1">
        {props.allowedPlugins.length > 0 && (
          <Popover
            open={insertMenuOpen()}
            onOpenChange={({ open }) => insertMenuOpen.set(open)}
            placement="top"
            align="start"
            class="w-60 p-1.5 gap-0.5"
            trigger={
              <Button
                variant="ghost"
                size="sm"
                iconOnly={!isTerminal}
                disabled={props.disabled || sending()}
                tooltip="Insert into message"
                accessibilityLabel="Insert into message"
                class="size-8 rounded-lg text-muted-foreground hover:text-foreground terminal:size-auto terminal:px-0"
              >
                {isTerminal ? (
                  <Text class="text-xs text-muted-foreground">+</Text>
                ) : (
                  <ChatIcon name="plus" size={18} class="tint-foreground/80" />
                )}
              </Button>
            }
          >
            <Text class="text-[11px] font-medium uppercase tracking-wider text-muted-foreground px-2.5 py-1">
              Insert
            </Text>

            <View
              role="button"
              accessibilityLabel="Insert plugin"
              onPress={openPluginDialog}
              class="flex-row items-center gap-2.5 px-2.5 py-2 rounded-lg hover:bg-accent transition-colors"
            >
              <View class="size-7 rounded-md bg-primary/12 border border-primary/20 items-center justify-center shrink-0">
                <ChatIcon name="blocks" size={14} class="tint-primary" />
              </View>
              <View class="flex-1 min-w-0">
                <Text class="text-sm font-medium text-foreground">Plugin</Text>
                <Text class="text-xs text-muted-foreground">
                  Send an interactive plugin
                </Text>
              </View>
            </View>
          </Popover>
        )}

        <Textarea
          ref={(ref) => {
            textareaRef = ref;
          }}
          value={text()}
          variant="unstyled"
          size="md"
          submitBehavior="submit"
          disabled={props.disabled || sending()}
          placeholder={props.placeholder}
          accessibilityLabel={props.placeholder}
          class="flex-1 max-h-44 text-sm py-0"
          onChange={({ value }) => {
            text.set(value);
            caret.set(value.length);
          }}
          onSelectionChange={({ end }) => caret.set(end)}
          onSubmit={() => void handleTextareaSubmit()}
        />

        <View class="flex-row items-center gap-1 self-center">
          <Popover
            open={emojiOpen()}
            onOpenChange={({ open }) => emojiOpen.set(open)}
            placement="top"
            align="end"
            class="w-72 p-2"
            trigger={
              <Button
                variant="ghost"
                size="sm"
                iconOnly={!isTerminal}
                disabled={props.disabled || sending()}
                tooltip="Add emoji"
                accessibilityLabel="Add emoji"
                class="size-8 text-muted-foreground hover:text-foreground terminal:size-auto terminal:px-0"
              >
                {isTerminal ? (
                  <Text class="text-xs text-muted-foreground">:)</Text>
                ) : (
                  <ChatIcon name="smile" size={20} class="tint-foreground/80" />
                )}
              </Button>
            }
          >
            <EmojiPicker
              columns={8}
              placeholder="Search emoji..."
              class="h-64"
              onSelect={({ emoji }) => insertEmoji(emoji)}
              onCancel={() => emojiOpen.set(false)}
            />
          </Popover>

          {!platform.desktop && (
            <Button
              size="xs"
              iconOnly
              variant={hasText() ? "default" : "ghost"}
              loading={sending()}
              disabled={!hasText() || props.disabled || sending()}
              onPress={() => void submit()}
              accessibilityLabel="Send message"
              class="size-7"
            >
              <ChatIcon
                name="sendHorizontal"
                size={15}
                class={hasText() ? "tint-primary-foreground" : "tint-muted-foreground"}
              />
            </Button>
          )}
        </View>
      </View>

      <PluginPickerDialog
        mode="message"
        open={pluginDialogOpen}
        onOpenChange={(open) => {
          pluginDialogOpen.set(open);
          if (!open) {
            pluginDialogError.set(null);
          }
        }}
        allowed={() => props.allowedPlugins}
        busy={sending}
        disabled={() => props.disabled}
        error={pluginDialogError}
        initialCaption={text}
        onSubmit={submitPlugin}
      />
    </View>
  );
}
