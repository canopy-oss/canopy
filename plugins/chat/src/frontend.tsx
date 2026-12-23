import {
  computed,
  horizontalSizeClass,
  List,
  type ListRef,
  mount,
  resource,
  signal,
  Text,
  View,
} from "nsh";
import {
  Alert,
  AlertDescription,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Icon,
  Separator,
  Spinner,
} from "nsh-longbridge";
import { CanopyProvider, useCanopy } from "@canopy/plugin-sdk/client";
import {
  AgentStatusStore,
  buildTimelineRows,
  formatError,
  MessageStore,
  type TimelineRow,
} from "./chat";
import { Composer } from "./components/Composer";
import { MessageRow } from "./components/MessageRow";
import { ThreadPanel } from "./components/ThreadPanel";
import type ChatService from "./service";
import type { ChatMessage } from "./service";

const PAGE_SIZE = 50;

function App() {
  const { rpc, linkState, currentUser, onEvent, listUsers, useUsers } = useCanopy<ChatService>();

  const activeThreadId = signal<string | null>(null);
  const loadingOlderMain = signal(false);
  const loadingOlderThread = signal(false);
  const error = signal<string | null>(null);
  let mainListRef: ListRef | null = null;
  const compact = () => horizontalSizeClass() === "compact";
  const isDisconnected = () => linkState() !== "connected";

  const mainMessages = resource(
    () => (linkState() === "connected" ? true : null),
    async () => MessageStore.fromPage(await rpc.list_messages(PAGE_SIZE)),
  );

  const agentStatuses = resource(
    () => (linkState() === "connected" ? true : null),
    async () => AgentStatusStore.fromList(await rpc.list_agent_statuses()),
    { initialValue: new AgentStatusStore() },
  );

  const threadReplies = resource(
    () => (linkState() === "connected" && activeThreadId() ? activeThreadId() : null),
    async (threadId) => MessageStore.fromPage(await rpc.list_thread(threadId, PAGE_SIZE)),
  );

  onEvent((event) => {
    switch (event.name) {
      case "chat.message_created":
      case "chat.message_updated": {
        const store = mainMessages();

        if (store) {
          mainMessages.mutate(store.upsert(event.payload));
        }

        break;
      }
      case "chat.message_deleted": {
        const store = mainMessages();

        if (store) {
          mainMessages.mutate(store.remove(event.payload.id));
        }

        if (activeThreadId() === event.payload.id) {
          activeThreadId.set(null);
        }

        break;
      }
      case "chat.reply_created":
      case "chat.reply_updated": {
        if (event.payload.thread_id && event.payload.thread_id === activeThreadId()) {
          const store = threadReplies();

          if (store) {
            threadReplies.mutate(store.upsert(event.payload));
          }
        }

        break;
      }
      case "chat.reply_deleted": {
        if (event.payload.thread_id && event.payload.thread_id === activeThreadId()) {
          const store = threadReplies();

          if (store) {
            threadReplies.mutate(store.remove(event.payload.id));
          }
        }

        break;
      }
      case "chat.agent_status_updated": {
        const store = agentStatuses() ?? new AgentStatusStore();
        agentStatuses.mutate(store.upsert(event.payload));
        break;
      }
    }
  });

  const orderedMain = () => mainMessages()?.ordered() ?? [];
  const mainRows = (): TimelineRow[] => buildTimelineRows(orderedMain());
  const orderedReplies = () => threadReplies()?.ordered() ?? [];

  const activeParent = (): ChatMessage | null => {
    const id = activeThreadId();

    return id ? (mainMessages()?.get(id) ?? null) : null;
  };

  const referencedUserIds = () => {
    const ids = new Set<string>();

    const collectFromMessage = (msg: ChatMessage) => {
      if (msg.author_id) {
        ids.add(msg.author_id);
      }

      for (const uid of msg.mention_ids) {
        ids.add(uid);
      }

      for (const uid of msg.reply_author_ids) {
        ids.add(uid);
      }

      for (const uid of msg.subscribed_agent_ids) {
        ids.add(uid);
      }

      for (const reactors of Object.values(msg.reactions)) {
        for (const uid of reactors) {
          ids.add(uid);
        }
      }
    };

    for (const msg of orderedMain()) {
      collectFromMessage(msg);
    }

    for (const msg of orderedReplies()) {
      collectFromMessage(msg);
    }

    const statusStore = agentStatuses();

    if (statusStore) {
      for (const status of statusStore.statuses.values()) {
        ids.add(status.agent_id);
      }
    }

    return Array.from(ids);
  };

  const users = useUsers(referencedUserIds);

  const loadOlderMain = async () => {
    const store = mainMessages();

    if (!store?.nextCursor || loadingOlderMain() || isDisconnected()) {
      return;
    }

    loadingOlderMain.set(true);
    error.set(null);

    try {
      const page = await rpc.list_messages(PAGE_SIZE, store.nextCursor);
      const latest = mainMessages();

      if (latest) {
        mainMessages.mutate(latest.prependPage(page));
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      loadingOlderMain.set(false);
    }
  };

  const loadOlderThread = async () => {
    const threadId = activeThreadId();
    const store = threadReplies();

    if (!threadId || !store?.nextCursor || loadingOlderThread() || isDisconnected()) {
      return;
    }

    loadingOlderThread.set(true);
    error.set(null);

    try {
      const page = await rpc.list_thread(threadId, PAGE_SIZE, store.nextCursor);
      const latest = threadReplies();

      if (latest && activeThreadId() === threadId) {
        threadReplies.mutate(latest.prependPage(page));
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      loadingOlderThread.set(false);
    }
  };

  const sendMessage = async (body: string, mentionIds: string[]) => {
    error.set(null);

    try {
      const created = await rpc.send_message(body, mentionIds);
      const store = mainMessages();

      if (store) {
        mainMessages.mutate(store.upsert(created));
      }

      mainListRef?.scrollToEnd({ animated: true });

      if (created.subscribed_agent_ids.length > 0) {
        activeThreadId.set(created.id);
      }
    } catch (err: unknown) {
      error.set(formatError(err));
      throw err;
    }
  };

  const sendReply = async (body: string, mentionIds: string[]) => {
    const threadId = activeThreadId();

    if (!threadId) {
      return;
    }

    error.set(null);

    try {
      const created = await rpc.reply(threadId, body, mentionIds);
      const store = threadReplies();

      if (store && activeThreadId() === threadId) {
        threadReplies.mutate(store.upsert(created));
      }
    } catch (err: unknown) {
      error.set(formatError(err));
      throw err;
    }
  };

  const editMessage = async (message: ChatMessage, nextBody: string) => {
    error.set(null);

    try {
      const updated = await rpc.edit_message(message.id, nextBody, message.thread_id ?? undefined);

      if (message.thread_id) {
        const store = threadReplies();

        if (store && activeThreadId() === message.thread_id) {
          threadReplies.mutate(store.upsert(updated));
        }
      } else {
        const store = mainMessages();

        if (store) {
          mainMessages.mutate(store.upsert(updated));
        }
      }
    } catch (err: unknown) {
      error.set(formatError(err));
      throw err;
    }
  };

  const deleteMessage = async (message: ChatMessage) => {
    error.set(null);

    try {
      await rpc.delete_message(message.id, message.thread_id ?? undefined);

      if (message.thread_id) {
        const store = threadReplies();

        if (store && activeThreadId() === message.thread_id) {
          threadReplies.mutate(store.remove(message.id));
        }
      } else {
        const store = mainMessages();

        if (store) {
          mainMessages.mutate(store.remove(message.id));
        }

        if (activeThreadId() === message.id) {
          activeThreadId.set(null);
        }
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    }
  };

  const toggleReaction = async (message: ChatMessage, emoji: string) => {
    error.set(null);

    try {
      const updated = await rpc.toggle_reaction(message.id, emoji, message.thread_id ?? undefined);

      if (message.thread_id) {
        const store = threadReplies();

        if (store && activeThreadId() === message.thread_id) {
          threadReplies.mutate(store.upsert(updated));
        }
      } else {
        const store = mainMessages();

        if (store) {
          mainMessages.mutate(store.upsert(updated));
        }
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    }
  };

  const showMainPane = computed(() => !compact() || activeParent() === null);
  const showInitialLoading = computed(
    () => !mainMessages() && (mainMessages.loading() || isDisconnected()),
  );
  const hasActiveThread = computed(() => activeParent() !== null);
  const threadRepliesReady = computed(
    () => threadReplies() !== undefined && !threadReplies.loading(),
  );
  const currentUserId = () => currentUser()?.id ?? null;

  return (
    <View class="flex-1 flex-row bg-background">
      {showMainPane() && (
        <View class="flex-1 min-w-0 bg-background">
          {isDisconnected() && (
            <View class="px-4 pt-3">
              <Alert variant="warning" icon="triangle-alert">
                <AlertDescription>Disconnected — waiting to reconnect...</AlertDescription>
              </Alert>
            </View>
          )}

          {error() !== null && (
            <View class="px-4 pt-3">
              <Alert variant="destructive" icon="octagon-x">
                <AlertDescription>{error()}</AlertDescription>
              </Alert>
            </View>
          )}

          {mainMessages.error() !== undefined && (
            <View class="px-4 pt-3">
              <Alert variant="destructive" icon="octagon-x">
                <AlertDescription>
                  Couldn’t load messages: {formatError(mainMessages.error())}
                </AlertDescription>
              </Alert>
            </View>
          )}

          {showInitialLoading() ? (
            <Empty class="flex-1">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <Spinner />
                </EmptyMedia>
                <EmptyTitle>
                  {isDisconnected() ? "Waiting for connection..." : "Loading chat..."}
                </EmptyTitle>
              </EmptyHeader>
            </Empty>
          ) : (
            <List
              ref={(node) => {
                mainListRef = node;
              }}
              each={mainRows()}
              keyExtractor={(row) => row.key}
              estimatedItemSize={76}
              initialScrollAtEnd
              maintainVisibleContentPosition={{
                autoscrollToBottomThreshold: 80,
                animated: true,
              }}
              onLoadMoreAtStart={() => void loadOlderMain()}
              loadMoreAtStartThreshold={0.5}
              class="flex-1"
              contentClass="py-2"
              header={
                loadingOlderMain() ? (
                  <View class="flex-row items-center justify-center gap-2 py-2.5">
                    <Spinner size="xs" />
                    <Text class="text-xs text-muted-foreground">Loading older messages...</Text>
                  </View>
                ) : undefined
              }
              empty={
                <Empty class="flex-1">
                  <EmptyHeader>
                    <EmptyMedia variant="icon">
                      <Icon name="activity" />
                    </EmptyMedia>
                    <EmptyTitle>No messages yet</EmptyTitle>
                    <EmptyDescription>
                      Start the conversation below or @mention an agent to spin up a thread.
                    </EmptyDescription>
                  </EmptyHeader>
                </Empty>
              }
            >
              {(row) =>
                row().kind === "date" ? (
                  <View class="flex-row items-center gap-3 px-4 py-3">
                    <Separator class="flex-1" />
                    <Text class="text-xs font-medium text-muted-foreground">
                      {(row() as { kind: "date"; label: string }).label}
                    </Text>
                    <Separator class="flex-1" />
                  </View>
                ) : (
                  <MessageRow
                    message={(row() as { kind: "message"; message: ChatMessage }).message}
                    grouped={(row() as { kind: "message"; grouped: boolean }).grouped}
                    users={users()}
                    currentUserId={currentUserId()}
                    disabled={isDisconnected()}
                    agentStatuses={
                      agentStatuses()?.activeForThread(
                        (row() as { kind: "message"; message: ChatMessage }).message.id,
                      ) ?? []
                    }
                    onOpenThread={(msg) => activeThreadId.set(msg.id)}
                    onEdit={editMessage}
                    onDelete={deleteMessage}
                    onToggleReaction={toggleReaction}
                  />
                )
              }
            </List>
          )}

          <Composer
            placeholder="Message #chat — Markdown supported, @ to mention..."
            hint="Enter to send · Shift+Enter for newline"
            disabled={isDisconnected()}
            listUsers={listUsers}
            onSend={sendMessage}
          />
        </View>
      )}

      {hasActiveThread() && (
        <ThreadPanel
          parent={activeParent()!}
          replies={orderedReplies()}
          repliesLoaded={threadRepliesReady()}
          loadingOlder={loadingOlderThread()}
          agentStatuses={agentStatuses()?.activeForThread(activeParent()!.id) ?? []}
          users={users()}
          currentUserId={currentUserId()}
          disabled={isDisconnected()}
          compact={compact()}
          listUsers={listUsers}
          onClose={() => activeThreadId.set(null)}
          onLoadOlder={loadOlderThread}
          onReply={sendReply}
          onEdit={editMessage}
          onDelete={deleteMessage}
          onToggleReaction={toggleReaction}
        />
      )}
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <App />
  </CanopyProvider>
));
