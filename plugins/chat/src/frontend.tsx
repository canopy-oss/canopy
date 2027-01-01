import {
  computed,
  horizontalSizeClass,
  List,
  type ListRef,
  mount,
  platform,
  resource,
  signal,
  Text,
  View,
} from "nsh";
import {
  Alert,
  AlertDescription,
  Button,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  ResizablePanel,
  ResizablePanelGroup,
  Separator,
  Skeleton,
  Spinner,
  Tabs,
  TabsClose,
  TabsList,
  TabsTrigger,
} from "nsh-longbridge";
import { CanopyProvider, PluginSurface, useCanopy } from "@canopy-oss/plugin-sdk/client";
import {
  AgentStatusStore,
  buildTimelineRows,
  formatError,
  MessageStore,
  type TimelineRow,
} from "./chat";
import { Composer } from "./components/Composer";
import { MessageRow } from "./components/MessageRow";
import { PluginPickerDialog, type PluginPickerSubmission } from "./components/PluginPickerDialog";
import { ThreadPanel } from "./components/ThreadPanel";
import { ChatIcon } from "./icons";
import type ChatService from "./service";
import type { ChatMessage, ChatMessageInput, ChatTab } from "./service";

const PAGE_SIZE = 50;
const MESSAGES_TAB_ID = "__messages__";

function ChatSkeleton() {
  return (
    <View class="flex-1 px-5 py-6 gap-5">
      {[0, 1, 2, 3].map((i) => (
        <View class="flex-row items-start gap-3">
          <Skeleton class="size-9 rounded-full shrink-0" />
          <View class="flex-1 gap-2 pt-0.5">
            <View class="flex-row items-center gap-2">
              <Skeleton class="h-3.5 w-28 rounded" />
              <Skeleton class="h-3 w-12 rounded" />
            </View>
            <Skeleton class={`h-3.5 rounded ${i % 2 === 0 ? "w-5/6" : "w-3/5"}`} />
            {i % 2 === 0 && <Skeleton class="h-3.5 w-2/5 rounded" />}
          </View>
        </View>
      ))}
    </View>
  );
}

function App() {
  const { rpc, linkState, currentUser, onEvent, listUsers, useUsers } = useCanopy<ChatService>();

  const activeTabId = signal<string>(MESSAGES_TAB_ID);
  const addTabOpen = signal(false);
  const tabBusy = signal(false);

  const activeThreadId = signal<string | null>(null);
  const threadWidth = signal(420);
  const loadingOlderMain = signal(false);
  const loadingOlderThread = signal(false);
  const error = signal<string | null>(null);
  let mainListRef: ListRef | null = null;
  const compact = () => horizontalSizeClass() === "compact";
  const isTerminal = platform.idiom === "terminal";
  const isDisconnected = () => linkState() !== "connected";

  const allowedTabPlugins = resource(
    () => (linkState() === "connected" ? true : null),
    async () => (await rpc.allowed_tab_plugins()) ?? [],
    { initialValue: [] },
  );

  const childTabs = resource(
    () => (linkState() === "connected" ? true : null),
    async () => (await rpc.list_tabs()) ?? [],
    { initialValue: [] as ChatTab[] },
  );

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
      case "chat.tab_created": {
        const existing = childTabs() ?? [];
        const next = existing.filter(
          (t) => t.plugin.instance_id !== event.payload.plugin.instance_id,
        );
        childTabs.mutate([...next, event.payload]);
        break;
      }
      case "chat.tab_deleted": {
        const existing = childTabs() ?? [];
        childTabs.mutate(
          existing.filter((t) => t.plugin.instance_id !== event.payload.plugin.instance_id),
        );

        if (activeTabId() === event.payload.plugin.instance_id) {
          activeTabId.set(MESSAGES_TAB_ID);
        }

        break;
      }
    }
  });

  const orderedMain = () => mainMessages()?.ordered() ?? [];
  const mainRows = (): TimelineRow[] => buildTimelineRows(orderedMain());
  const orderedReplies = () => threadReplies()?.ordered() ?? [];
  const tabs = () => childTabs() ?? [];
  const activeTab = () =>
    tabs().find((t) => t.plugin.instance_id === activeTabId()) ?? null;
  const showTabBar = () => allowedTabPlugins().length > 0 || tabs().length > 0;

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

  const openAddTabDialog = () => {
    error.set(null);
    addTabOpen.set(true);
  };

  const createTab = async (submission: PluginPickerSubmission) => {
    if (tabBusy() || isDisconnected()) {
      return;
    }

    tabBusy.set(true);
    error.set(null);

    try {
      const created = await rpc.create_tab(
        submission.name,
        submission.plugin.name,
        Object.keys(submission.userConfig).length > 0 ? submission.userConfig : undefined,
      );
      const existing = tabs().filter(
        (t) => t.plugin.instance_id !== created.plugin.instance_id,
      );

      childTabs.mutate([...existing, created]);
      activeTabId.set(created.plugin.instance_id);
      addTabOpen.set(false);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      tabBusy.set(false);
    }
  };

  const deleteTab = async (tab: ChatTab) => {
    if (tabBusy() || isDisconnected()) {
      return;
    }

    tabBusy.set(true);
    error.set(null);

    try {
      await rpc.delete_tab(tab.plugin.instance_id);
      childTabs.mutate(tabs().filter((t) => t.plugin.instance_id !== tab.plugin.instance_id));

      if (activeTabId() === tab.plugin.instance_id) {
        activeTabId.set(MESSAGES_TAB_ID);
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      tabBusy.set(false);
    }
  };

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

  const sendMessage = async (message: ChatMessageInput, mentionIds: string[]) => {
    error.set(null);

    try {
      const created = await rpc.send_message(message, mentionIds);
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

  const sendReply = async (message: ChatMessageInput, mentionIds: string[]) => {
    const threadId = activeThreadId();

    if (!threadId) {
      return;
    }

    error.set(null);

    try {
      const created = await rpc.reply(threadId, message, mentionIds);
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

  const showInitialLoading = computed(
    () => !mainMessages() && (mainMessages.loading() || isDisconnected()),
  );
  const hasActiveThread = computed(() => activeParent() !== null);
  const threadRepliesReady = computed(
    () => threadReplies() !== undefined && !threadReplies.loading(),
  );
  const currentUserId = () => currentUser()?.id ?? null;

  const mainPane = (
    <View class="flex-1 min-w-0 bg-card">
      {isDisconnected() && (
        <View class="px-5 pt-3">
          <Alert variant="warning" icon="triangle-alert">
            <AlertDescription>Disconnected — waiting to reconnect...</AlertDescription>
          </Alert>
        </View>
      )}

      {error() !== null && (
        <View class="px-5 pt-3">
          <Alert variant="destructive" icon="octagon-x">
            <AlertDescription>{error()}</AlertDescription>
          </Alert>
        </View>
      )}

      {mainMessages.error() !== undefined && (
        <View class="px-5 pt-3">
          <Alert variant="destructive" icon="octagon-x">
            <AlertDescription>
              Couldn’t load messages: {formatError(mainMessages.error())}
            </AlertDescription>
          </Alert>
        </View>
      )}

      {showInitialLoading() ? (
        <ChatSkeleton />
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
          contentClass="py-3 terminal:py-0"
          header={
            loadingOlderMain() ? (
              <View class="flex-row items-center justify-center gap-2 py-2.5 terminal:py-0">
                <Spinner size="xs" />
                <Text class="text-xs text-muted-foreground">Loading older messages...</Text>
              </View>
            ) : undefined
          }
          empty={
            <Empty class="flex-1">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <ChatIcon name="messageSquare" size={20} class="tint-muted-foreground" />
                </EmptyMedia>
                <EmptyTitle>Start the conversation</EmptyTitle>
                <EmptyDescription>
                  Send a message below or @mention an agent to collaborate in a thread.
                </EmptyDescription>
              </EmptyHeader>
            </Empty>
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
                  <View class="flex-row items-center gap-3 px-5 py-3 terminal:px-2 terminal:py-0 terminal:gap-1">
                    <Separator class="flex-1" />
                    <View class="rounded-full border border-border bg-card px-3 py-0.5 terminal:border-0 terminal:px-1 terminal:py-0">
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
                    grouped={msg().grouped}
                    users={users()}
                    currentUserId={currentUserId()}
                    disabled={isDisconnected()}
                    agentStatuses={
                      agentStatuses()?.activeForThread(msg().message.id) ?? []
                    }
                    onOpenThread={(m) => activeThreadId.set(m.id)}
                    onEdit={editMessage}
                    onDelete={deleteMessage}
                    onToggleReaction={toggleReaction}
                  />
                )}
              </If>
            );
          }}
        </List>
      )}

      <Composer
        placeholder="Message channel"
        disabled={isDisconnected()}
        currentUserId={currentUserId()}
        allowedPlugins={allowedTabPlugins()}
        listUsers={listUsers}
        onSend={sendMessage}
      />
    </View>
  );

  const threadNode = () => (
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
      allowedPlugins={allowedTabPlugins()}
      listUsers={listUsers}
      onClose={() => activeThreadId.set(null)}
      onLoadOlder={loadOlderThread}
      onReply={sendReply}
      onEdit={editMessage}
      onDelete={deleteMessage}
      onToggleReaction={toggleReaction}
    />
  );

  return (
    <View class="flex-1 bg-card">
      {showTabBar() && (
        <View class="h-11 flex-row items-center gap-1 px-4 border-b border-border bg-card terminal:h-auto terminal:px-2 terminal:py-0 terminal:gap-2 terminal:border-b-0">
          <Tabs
            value={activeTabId()}
            onChange={({ value }) => activeTabId.set(value)}
            class="shrink min-w-0 h-full justify-end terminal:h-auto"
          >
            <TabsList
              variant="line"
              size="md"
              class="border-b-0 gap-0.5 h-full items-center terminal:h-auto"
            >
              <TabsTrigger
                value={MESSAGES_TAB_ID}
                textValue="Messages"
                class="h-full px-3 gap-2 terminal:h-auto terminal:px-0"
              >
                {!isTerminal && (
                  <ChatIcon
                    name="messageSquare"
                    size={15}
                    class={
                      activeTabId() === MESSAGES_TAB_ID
                        ? "tint-foreground"
                        : "tint-foreground/65"
                    }
                  />
                )}
                <Text
                  class={`text-sm ${
                    activeTabId() === MESSAGES_TAB_ID
                      ? "font-semibold text-foreground"
                      : "text-muted-foreground"
                  }`}
                >
                  Messages
                </Text>
              </TabsTrigger>

              {tabs().map((tab) => {
                const selected = activeTabId() === tab.plugin.instance_id;

                return (
                  <TabsTrigger
                    value={tab.plugin.instance_id}
                    textValue={tab.name}
                    class="group h-full pl-3 pr-2 gap-2 terminal:h-auto terminal:px-0"
                    onClose={() => void deleteTab(tab)}
                  >
                    <Text
                      class={`text-sm ${
                        selected
                          ? "font-semibold text-foreground"
                          : "text-muted-foreground"
                      }`}
                    >
                      {tab.name}
                    </Text>
                    {!isTerminal && (
                      <TabsClose
                        class="opacity-0 group-hover:opacity-100 transition-opacity -mr-1"
                        accessibilityLabel={`Close ${tab.name}`}
                      />
                    )}
                  </TabsTrigger>
                );
              })}
            </TabsList>
          </Tabs>

          {allowedTabPlugins().length > 0 && (
            <Button
              variant="outline"
              size="xs"
              icon={isTerminal ? undefined : "plus"}
              iconOnly={!isTerminal}
              disabled={tabBusy() || isDisconnected()}
              onPress={openAddTabDialog}
              tooltip="Add tab"
              accessibilityLabel="Add tab"
              class="ml-1 size-7 rounded-md text-muted-foreground hover:text-foreground terminal:ml-0 terminal:size-auto terminal:px-0 terminal:border-0"
            >
              {isTerminal ? <Text class="text-xs text-muted-foreground">+</Text> : undefined}
            </Button>
          )}
        </View>
      )}
      {isTerminal && showTabBar() && <Separator />}

      {activeTab() ? (
        <PluginSurface
          instanceId={activeTab()!.plugin.instance_id}
          name={activeTab()!.plugin.name}
          class="flex-1"
        />
      ) : !hasActiveThread() ? (
        mainPane
      ) : compact() ? (
        threadNode()
      ) : (
        <ResizablePanelGroup axis="horizontal" class="flex-1">
          <ResizablePanel minSize={isTerminal ? 200 : 320}>{mainPane}</ResizablePanel>
          <ResizablePanel
            preferredSize={isTerminal ? 280 : threadWidth()}
            minSize={isTerminal ? 192 : 320}
            maxSize={640}
            fixed
            onResize={({ size }) => threadWidth.set(size)}
          >
            {threadNode()}
          </ResizablePanel>
        </ResizablePanelGroup>
      )}

      <PluginPickerDialog
        mode="tab"
        open={addTabOpen}
        onOpenChange={(open) => addTabOpen.set(open)}
        allowed={allowedTabPlugins}
        busy={tabBusy}
        disabled={isDisconnected}
        error={error}
        onSubmit={createTab}
      />
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <App />
  </CanopyProvider>
));
