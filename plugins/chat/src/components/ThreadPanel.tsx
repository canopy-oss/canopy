import { computed, List, type ListRef, Text, View } from "nsh";
import {
  Alert,
  AlertDescription,
  Badge,
  Button,
  Icon,
  Separator,
  Spinner,
} from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy/plugin-sdk/client";
import { buildTimelineRows, type TimelineRow } from "../chat";
import type { AgentStatus, ChatMessage } from "../service";
import { Composer } from "./Composer";
import { MessageRow } from "./MessageRow";

export interface ThreadPanelProps {
  parent: ChatMessage;
  replies: readonly ChatMessage[];
  repliesLoaded: boolean;
  loadingOlder: boolean;
  agentStatuses: readonly AgentStatus[];
  users: Record<string, UserProfile>;
  currentUserId: string | null;
  disabled: boolean;
  compact: boolean;
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onClose: () => void;
  onLoadOlder: () => Promise<void>;
  onReply: (body: string, mentionIds: string[]) => Promise<void>;
  onEdit: (message: ChatMessage, nextBody: string) => Promise<void>;
  onDelete: (message: ChatMessage) => Promise<void>;
  onToggleReaction: (message: ChatMessage, emoji: string) => Promise<void>;
}

export function ThreadPanel(props: ThreadPanelProps) {
  let listRef: ListRef | null = null;
  const rows = (): TimelineRow[] => buildTimelineRows(props.replies);
  const subscribedAgents = () => props.parent.subscribed_agent_ids;
  const repliesReady = computed(() => props.repliesLoaded);

  const handleReply = async (body: string, mentionIds: string[]) => {
    await props.onReply(body, mentionIds);
    listRef?.scrollToEnd({ animated: true });
  };

  const replyHint = () => {
    if (subscribedAgents().length > 0) {
      const names = subscribedAgents()
        .map((id) => `@${props.users[id]?.displayName ?? id}`)
        .join(", ");

      return `Replies auto-prompt ${names}`;
    }

    return "Markdown supported · Shift+Enter for newline";
  };

  return (
    <View
      class={
        props.compact
          ? "flex-1 bg-background"
          : "w-[420px] max-w-[48%] border-l border-border bg-background"
      }
    >
      <View class="flex-row items-center justify-between gap-2 px-4 py-3 border-b border-border bg-card/50">
        <View class="flex-row items-center gap-2 min-w-0">
          {props.compact && (
            <Button
              variant="ghost"
              size="xs"
              icon="chevron-left"
              onPress={props.onClose}
              accessibilityLabel="Back to chat"
            >
              Back
            </Button>
          )}

          <Text class="text-sm font-semibold text-foreground">Thread</Text>

          <Badge variant="secondary">{String(props.parent.reply_count)}</Badge>
        </View>

        <Button
          variant="ghost"
          size="xs"
          icon="x"
          iconOnly
          onPress={props.onClose}
          accessibilityLabel="Close thread"
        />
      </View>

      {subscribedAgents().length > 0 && (
        <View class="flex-row items-center flex-wrap gap-1.5 px-4 py-2 border-b border-border/60 bg-muted/25">
          <Text class="text-xs text-muted-foreground">Auto-prompting:</Text>
          {subscribedAgents().map((agentId) => (
            <Badge variant="outline">@{props.users[agentId]?.displayName ?? agentId}</Badge>
          ))}
        </View>
      )}

      {!repliesReady() ? (
        <View class="flex-1 items-center justify-center gap-2">
          <Spinner size="sm" />
          <Text class="text-xs text-muted-foreground">Loading thread...</Text>
        </View>
      ) : (
        <List
          ref={(node) => {
            listRef = node;
          }}
          each={rows()}
          keyExtractor={(row) => row.key}
          estimatedItemSize={72}
          initialScrollAtEnd
          maintainVisibleContentPosition={{
            autoscrollToBottomThreshold: 80,
            animated: true,
          }}
          onLoadMoreAtStart={() => void props.onLoadOlder()}
          loadMoreAtStartThreshold={0.5}
          class="flex-1"
          header={
            <View class="gap-2 pb-2">
              <MessageRow
                message={props.parent}
                grouped={false}
                users={props.users}
                currentUserId={props.currentUserId}
                disabled={props.disabled}
                inThread
                onEdit={props.onEdit}
                onDelete={props.onDelete}
                onToggleReaction={props.onToggleReaction}
              />

              <View class="flex-row items-center gap-3 px-4 py-1">
                <Separator class="flex-1" />
                <Text class="text-xs font-medium text-muted-foreground">
                  {props.parent.reply_count === 0
                    ? "No replies yet"
                    : props.parent.reply_count === 1
                      ? "1 reply"
                      : `${props.parent.reply_count} replies`}
                </Text>
                <Separator class="flex-1" />
              </View>

              {props.loadingOlder && (
                <View class="flex-row items-center justify-center gap-2 py-2">
                  <Spinner size="xs" />
                  <Text class="text-xs text-muted-foreground">Loading older replies...</Text>
                </View>
              )}
            </View>
          }
        footer={
          props.agentStatuses.length > 0 ? (
            <View class="px-4 py-2 gap-2">
              {props.agentStatuses.map((status) => {
                const agentName = props.users[status.agent_id]?.displayName ?? status.agent_id;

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
                  <View class="flex-row items-start gap-2.5 rounded-md border border-border bg-card px-3 py-2">
                    <View class="pt-0.5">
                      {status.state === "done" ? (
                        <Icon name="circle-check" />
                      ) : (
                        <Spinner size="xs" />
                      )}
                    </View>

                    <View class="flex-1 min-w-0 gap-0.5">
                      <View class="flex-row items-center gap-1.5">
                        <Text class="text-xs font-semibold text-foreground">{agentName}</Text>
                        <Badge variant="outline">{status.state}</Badge>
                      </View>

                      {status.summary.length > 0 && (
                        <Text class="text-xs text-muted-foreground">{status.summary}</Text>
                      )}

                      {status.detail && (
                        <Text class="text-xs text-muted-foreground/80">{status.detail}</Text>
                      )}
                    </View>
                  </View>
                );
              })}
            </View>
          ) : undefined
        }
      >
        {(row) =>
          row().kind === "date" ? (
            <View class="flex-row items-center gap-3 px-4 py-2">
              <Separator class="flex-1" />
              <Text class="text-xs font-medium text-muted-foreground">
                {(row() as { kind: "date"; label: string }).label}
              </Text>
              <Separator class="flex-1" />
            </View>
          ) : (
            <MessageRow
              message={(row() as { kind: "message"; message: ChatMessage }).message}
              grouped={false}
              users={props.users}
              currentUserId={props.currentUserId}
              disabled={props.disabled}
              inThread
              onEdit={props.onEdit}
              onDelete={props.onDelete}
              onToggleReaction={props.onToggleReaction}
            />
          )
        }
      </List>
      )}

      <Composer
        placeholder="Reply in thread..."
        hint={replyHint()}
        disabled={props.disabled}
        inThread
        listUsers={props.listUsers}
        onSend={handleReply}
      />
    </View>
  );
}
