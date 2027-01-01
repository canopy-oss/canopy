import { computed, List, type ListRef, platform, Text, View } from "nsh";
import {
  Alert,
  AlertDescription,
  Button,
  Icon,
  Separator,
  Shimmer,
  Skeleton,
  Spinner,
} from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy-oss/plugin-sdk/client";
import { buildTimelineRows, type TimelineRow } from "../chat";
import { ChatIcon } from "../icons";
import type {
  AgentStatus,
  AllowedTabDescriptor,
  ChatMessage,
  ChatMessageInput,
} from "../service";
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
  allowedPlugins: readonly AllowedTabDescriptor[];
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onClose: () => void;
  onLoadOlder: () => Promise<void>;
  onReply: (message: ChatMessageInput, mentionIds: string[]) => Promise<void>;
  onEdit: (message: ChatMessage, nextBody: string) => Promise<void>;
  onDelete: (message: ChatMessage) => Promise<void>;
  onToggleReaction: (message: ChatMessage, emoji: string) => Promise<void>;
}

function ThreadSkeleton() {
  return (
    <View class="flex-1 p-5 gap-4">
      {[0, 1, 2].map(() => (
        <View class="flex-row items-start gap-3">
          <Skeleton class="size-9 rounded-full shrink-0" />
          <View class="flex-1 gap-2 pt-1">
            <Skeleton class="h-3 w-28 rounded" />
            <Skeleton class="h-3.5 w-full rounded" />
            <Skeleton class="h-3.5 w-2/3 rounded" />
          </View>
        </View>
      ))}
    </View>
  );
}

export function ThreadPanel(props: ThreadPanelProps) {
  let listRef: ListRef | null = null;
  const isTerminal = platform.idiom === "terminal";
  const rows = (): TimelineRow[] => buildTimelineRows(props.replies);
  const subscribedAgents = () => props.parent.subscribed_agent_ids;
  const repliesReady = computed(() => props.repliesLoaded);

  const handleReply = async (message: ChatMessageInput, mentionIds: string[]) => {
    await props.onReply(message, mentionIds);
    listRef?.scrollToEnd({ animated: true });
  };

  const replyHint = () => {
    if (subscribedAgents().length > 0) {
      const names = subscribedAgents()
        .map((id) => `@${props.users[id]?.displayName ?? id}`)
        .join(", ");

      return `Replies auto-prompt ${names}`;
    }

    return undefined;
  };

  return (
    <View class="flex-1 bg-card">
      <View class="h-11 flex-row items-center justify-between gap-2 px-4 border-b border-border bg-card terminal:h-auto terminal:px-2 terminal:py-0 terminal:gap-1">
        <View class="flex-row items-center gap-2 min-w-0 terminal:gap-1">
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

          {!isTerminal && <ChatIcon name="messageSquare" size={14} class="tint-foreground/80" />}
          <Text class="text-sm font-semibold text-foreground">Thread</Text>
        </View>

        <Button
          variant="ghost"
          size="xs"
          icon={isTerminal ? undefined : "x"}
          iconOnly={!isTerminal}
          onPress={props.onClose}
          tooltip="Close thread"
          accessibilityLabel="Close thread"
          class="text-muted-foreground hover:text-foreground terminal:px-0"
        >
          {isTerminal ? <Text class="text-xs">×</Text> : undefined}
        </Button>
      </View>

      {subscribedAgents().length > 0 && (
        <View class="flex-row items-center flex-wrap gap-1.5 px-4 py-2 border-b border-border/60 bg-primary/5 terminal:px-2 terminal:py-0 terminal:gap-1">
          {!isTerminal && <ChatIcon name="sparkles" size={12} class="tint-primary" />}
          <Text class="text-xs text-muted-foreground">Auto-prompting</Text>
          {subscribedAgents().map((agentId) => (
            <Text class="text-xs font-medium text-primary">
              @{props.users[agentId]?.displayName ?? agentId}
            </Text>
          ))}
        </View>
      )}

      {!repliesReady() ? (
        <ThreadSkeleton />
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
          contentClass="pb-2"
          header={
            <View class="gap-1 pb-1">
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

              <View class="flex-row items-center gap-3 px-5 py-2 terminal:px-2 terminal:py-0 terminal:gap-1">
                <Text class="text-xs font-medium text-muted-foreground shrink-0">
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
              <View class="px-5 py-2.5 gap-2">
                {props.agentStatuses.map((status) => {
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
                    <View class="flex-row items-start gap-2.5 rounded-xl border border-primary/25 bg-primary/5 px-3.5 py-2.5">
                      <View class="pt-0.5">
                        {status.state === "done" ? (
                          <Icon name="circle-check" size="xs" />
                        ) : (
                          <Spinner size="xs" />
                        )}
                      </View>

                      <View class="flex-1 min-w-0 gap-0.5">
                        <View class="flex-row items-center gap-1.5">
                          <Text class="text-xs font-semibold text-foreground">{agentName}</Text>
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
            ) : undefined
          }
        >
          {(row) => {
            const messageRow = computed(() => {
              const current = row();

              return current.kind === "message" ? current : null;
            });

            const dateLabel = computed(() => {
              const current = row();

              return current.kind === "date" ? current.label : "";
            });

            return (
              <If
                when={messageRow()}
                else={
                  <View class="flex-row items-center gap-3 px-5 py-2.5 terminal:px-2 terminal:py-0 terminal:gap-1">
                    <Separator class="flex-1" />
                    <View class="rounded-full border border-border bg-card px-2.5 py-0.5 terminal:border-0 terminal:px-1 terminal:py-0">
                      <Text class="text-xs font-medium text-muted-foreground">
                        {dateLabel()}
                      </Text>
                    </View>
                    <Separator class="flex-1" />
                  </View>
                }
              >
                {(msg) => (
                  <MessageRow
                    message={msg().message}
                    grouped={false}
                    users={props.users}
                    currentUserId={props.currentUserId}
                    disabled={props.disabled}
                    inThread
                    onEdit={props.onEdit}
                    onDelete={props.onDelete}
                    onToggleReaction={props.onToggleReaction}
                  />
                )}
              </If>
            );
          }}
        </List>
      )}

      <Composer
        placeholder="Reply in thread"
        hint={replyHint()}
        disabled={props.disabled}
        inThread
        currentUserId={props.currentUserId}
        allowedPlugins={props.allowedPlugins}
        listUsers={props.listUsers}
        onSend={handleReply}
      />
    </View>
  );
}
