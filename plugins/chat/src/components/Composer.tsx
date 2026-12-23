import { platform, resource, signal, Text, View } from "nsh";
import { EmojiPicker } from "nsh/base";
import { Avatar, AvatarBadge, Button, Popover, Spinner, Textarea } from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy/plugin-sdk/client";
import { collectMentionIds, findActiveMention, formatMentionToken } from "../chat";
import { ChatIcon } from "../icons";

export interface ComposerProps {
  placeholder: string;
  hint?: string;
  disabled: boolean;
  inThread?: boolean;
  currentUserId?: string | null;
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onSend: (body: string, mentionIds: string[]) => Promise<void>;
}

export function Composer(props: ComposerProps) {
  const text = signal("");
  const caret = signal(0);
  const sending = signal(false);
  const emojiOpen = signal(false);
  const trackedMentions = signal<Map<string, string>>(new Map());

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

      return page.users;
    },
    { initialValue: [] as UserProfile[] },
  );

  const selectMention = (user: UserProfile) => {
    const match = activeMention();
    const current = text();
    const token = formatMentionToken(user);

    let nextText: string;
    let nextCaret: number;

    if (match) {
      nextText = `${current.slice(0, match.start)}${token} ${current.slice(match.end)}`;
      nextCaret = match.start + token.length + 1;
    } else {
      const prefix = current.length > 0 && !/\s$/.test(current) ? " " : "";
      nextText = `${current}${prefix}${token} `;
      nextCaret = nextText.length;
    }

    const nextMap = new Map(trackedMentions());
    nextMap.set(token, user.id);

    trackedMentions.set(nextMap);
    text.set(nextText);
    caret.set(nextCaret);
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
      await props.onSend(body, mentionIds);
      text.set("");
      caret.set(0);
      trackedMentions.set(new Map());
    } finally {
      sending.set(false);
    }
  };

  const mentionMatches = () =>
    (suggestions() ?? []).filter((user) => !props.currentUserId || user.id !== props.currentUserId);
  const hasText = () => text().trim().length > 0;

  return (
    <View class="px-4 pb-4 pt-1 gap-2">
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

          {suggestions.loading() && mentionMatches().length === 0 && (
            <View class="flex-row items-center gap-2 px-2.5 py-2">
              <Spinner size="xs" />
              <Text class="text-xs text-muted-foreground">Searching people & agents...</Text>
            </View>
          )}

          {!suggestions.loading() && mentionMatches().length === 0 && (
            <Text class="text-xs text-muted-foreground px-2.5 py-2">No matching users</Text>
          )}

          {mentionMatches().map((user) => {
            const isAgent = user.kind === "agent";

            return (
              <View
                role="button"
                onPress={() => selectMention(user)}
                class="flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg hover:bg-accent transition-colors"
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

      <View class="flex-row items-center gap-2 rounded-xl border border-border bg-muted/75 px-4 py-2 min-h-12">
        <Textarea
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
          onSubmit={() => void submit()}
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
                iconOnly
                disabled={props.disabled || sending()}
                tooltip="Add emoji"
                accessibilityLabel="Add emoji"
                class="size-8 text-muted-foreground hover:text-foreground"
              >
                <ChatIcon name="smile" size={20} class="tint-foreground/80" />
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
    </View>
  );
}
