import { resource, signal, Text, View } from "nsh";
import { Avatar, AvatarBadge, Button, Spinner, Textarea } from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy/plugin-sdk/client";
import { collectMentionIds, findActiveMention, formatMentionToken } from "../comments";
import { DocIcon } from "../icons";

export interface CommentComposerProps {
  placeholder: string;
  submitLabel: string;
  disabled: boolean;
  inThread?: boolean;
  autoFocus?: boolean;
  currentUserId?: string | null;
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onSubmit: (body: string, mentionIds: string[]) => Promise<void>;
  onCancel?: () => void;
  testIDPrefix?: string;
}

export function CommentComposer(props: CommentComposerProps) {
  const text = signal("");
  const caret = signal(0);
  const sending = signal(false);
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

  const submit = async () => {
    const body = text().trim();

    if (!body || sending() || props.disabled) {
      return;
    }

    const mentionIds = collectMentionIds(body, trackedMentions());
    sending.set(true);

    try {
      await props.onSubmit(body, mentionIds);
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
  const prefix = props.testIDPrefix ?? "comment-composer";

  return (
    <View class="gap-2">
      {activeMention() !== null && (
        <View
          class="rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg"
          testID={`${prefix}-mention-menu`}
        >
          <View class="flex-row items-center justify-between px-2.5 py-1.5">
            <Text class="text-xs font-medium uppercase tracking-wider text-muted-foreground">
              Mention
            </Text>

            <Text class="text-xs text-muted-foreground">
              {props.inThread ? "Agents join thread" : "Agents can reply & edit"}
            </Text>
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
                testID={`${prefix}-mention-option`}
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
                    <DocIcon name="sparkles" size={11} class="tint-primary" />
                    <Text class="text-xs font-medium text-primary">Agent</Text>
                  </View>
                )}
              </View>
            );
          })}
        </View>
      )}

      <View class="rounded-xl border border-border bg-muted/75 px-3.5 py-2.5 gap-2">
        <Textarea
          value={text()}
          variant="unstyled"
          size="md"
          submitBehavior="submit"
          autoFocus={props.autoFocus}
          disabled={props.disabled || sending()}
          placeholder={props.placeholder}
          accessibilityLabel={props.placeholder}
          class="max-h-44 text-sm py-0"
          onChange={({ value }) => {
            text.set(value);
            caret.set(value.length);
          }}
          onSelectionChange={({ end }) => caret.set(end)}
          onSubmit={() => void submit()}
          testID={`${prefix}-input`}
        />

        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs text-muted-foreground">Type @ to mention</Text>

          <View class="flex-row items-center gap-1.5">
            {props.onCancel && (
              <Button
                size="sm"
                variant="ghost"
                disabled={sending()}
                onPress={props.onCancel}
                testID={`${prefix}-cancel`}
              >
                <Text class="text-xs font-medium">Cancel</Text>
              </Button>
            )}

            <Button
              size="sm"
              variant={hasText() ? "default" : "secondary"}
              loading={sending()}
              disabled={!hasText() || props.disabled || sending()}
              onPress={() => void submit()}
              testID={`${prefix}-submit`}
            >
              <Text class="text-xs font-medium">{props.submitLabel}</Text>
            </Button>
          </View>
        </View>
      </View>
    </View>
  );
}
