import { resource, signal, Text, View } from "nsh";
import { Avatar, Badge, Button, Spinner, Textarea } from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy/plugin-sdk/client";
import { collectMentionIds, findActiveMention, formatMentionToken } from "../chat";

export interface ComposerProps {
  placeholder: string;
  hint?: string;
  disabled: boolean;
  inThread?: boolean;
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onSend: (body: string, mentionIds: string[]) => Promise<void>;
}

export function Composer(props: ComposerProps) {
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

  const insertAtTrigger = () => {
    const current = text();
    const prefix = current.length > 0 && !/\s$/.test(current) ? " " : "";
    const next = `${current}${prefix}@`;

    text.set(next);
    caret.set(next.length);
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

  const mentionMatches = () => suggestions() ?? [];

  return (
    <View class="px-4 pb-4 pt-2 gap-2">
      {activeMention() !== null && (
        <View class="rounded-lg border border-border bg-popover p-1.5 gap-1">
          <View class="flex-row items-center justify-between px-2 py-1">
            <Text class="text-xs font-medium text-muted-foreground">
              Mention someone or an agent
            </Text>

            {props.inThread && (
              <Text class="text-[11px] text-muted-foreground">
                Mentioned agents join this thread
              </Text>
            )}
          </View>

          {suggestions.loading() && mentionMatches().length === 0 && (
            <View class="flex-row items-center gap-2 px-2 py-1.5">
              <Spinner size="xs" />
              <Text class="text-xs text-muted-foreground">Searching users...</Text>
            </View>
          )}

          {!suggestions.loading() && mentionMatches().length === 0 && (
            <Text class="text-xs text-muted-foreground px-2 py-1.5">No matching users</Text>
          )}

          {mentionMatches().map((user) => (
            <Button
              variant="ghost"
              size="sm"
              onPress={() => selectMention(user)}
              class="justify-between px-2 py-1.5 h-auto"
            >
              <View class="flex-row items-center gap-2 min-w-0">
                <Avatar
                  size="xs"
                  name={user.displayName}
                  fallbackClass={user.kind === "agent" ? "bg-primary/15 text-primary" : undefined}
                />
                <Text class="text-sm font-medium text-foreground">{user.displayName}</Text>
                {user.email && (
                  <Text class="text-xs text-muted-foreground">{user.email}</Text>
                )}
              </View>

              {user.kind === "agent" && (
                <Badge variant="secondary">
                  {props.inThread ? "Agent · joins thread" : "Agent · starts thread"}
                </Badge>
              )}
            </Button>
          ))}
        </View>
      )}

      <View class="rounded-lg border border-border bg-card px-3 py-2 gap-2">
        <Textarea
          value={text()}
          variant="unstyled"
          size="sm"
          submitBehavior="submit"
          disabled={props.disabled || sending()}
          placeholder={props.placeholder}
          accessibilityLabel={props.placeholder}
          class="max-h-40"
          onChange={({ value }) => {
            text.set(value);
            caret.set(value.length);
          }}
          onSelectionChange={({ end }) => caret.set(end)}
          onSubmit={() => void submit()}
        />

        <View class="flex-row items-center justify-between gap-2 pt-1 border-t border-border/60">
          <View class="flex-row items-center gap-1.5 min-w-0">
            <Button
              variant="ghost"
              size="xs"
              disabled={props.disabled || sending()}
              onPress={insertAtTrigger}
              accessibilityLabel="Insert mention"
            >
              @
            </Button>

            {props.hint && (
              <Text class="text-xs text-muted-foreground">{props.hint}</Text>
            )}
          </View>

          <Button
            size="xs"
            icon="arrow-right"
            loading={sending()}
            disabled={!text().trim() || props.disabled || sending()}
            onPress={() => void submit()}
            accessibilityLabel="Send message"
          >
            Send
          </Button>
        </View>
      </View>
    </View>
  );
}
