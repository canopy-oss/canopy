import {
  computed,
  horizontalSizeClass,
  List,
  mount,
  platform,
  resource,
  Scroll,
  signal,
  Text,
  View,
} from "nsh";
import {
  Alert,
  AlertDescription,
  Avatar,
  AvatarBadge,
  Badge,
  Button,
  Checkbox,
  DescriptionDetails,
  DescriptionItem,
  DescriptionList,
  DescriptionTerm,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Icon,
  Input,
  InputGroup,
  InputGroupAddon,
  Progress,
  ResizablePanel,
  ResizablePanelGroup,
  Separator,
  Skeleton,
  Spinner,
  Tabs,
  TabsList,
  TabsTrigger,
  Textarea,
} from "nsh-longbridge";
import { CanopyProvider, useCanopy } from "@canopy-oss/plugin-sdk/client";
import type TodoService from "./service";
import type { Todo } from "./service";
import { formatError, isNotFoundError, TodoList } from "./todo";

type FilterMode = "all" | "active" | "completed";

function formatShortDate(iso: string | null | undefined): string {
  if (!iso) {
    return "—";
  }

  const d = new Date(iso);

  if (Number.isNaN(d.getTime())) {
    return iso;
  }

  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

function TodoSkeleton() {
  return (
    <View class="gap-2 px-5 py-3">
      {[0, 1, 2, 3].map((i) => (
        <View class="flex-row items-center gap-3 px-3.5 py-3 rounded-xl">
          <Skeleton class="size-4 rounded" />
          <Skeleton class={`h-3.5 rounded ${i % 2 === 0 ? "w-3/5" : "w-2/5"}`} />
        </View>
      ))}
    </View>
  );
}

function App() {
  const { rpc, linkState, onEvent, listUsers, useUsers } = useCanopy<TodoService>();
  const title = signal("");
  const description = signal("");
  const filterMode = signal<FilterMode>("all");
  const assigneeSearch = signal("");
  const inspectorWidth = signal(340);
  const busy = signal(false);
  const error = signal<string | null>(null);
  const compact = () => horizontalSizeClass() === "compact";
  const isTerminal = platform.idiom === "terminal";

  const tasks = resource(
    () => (linkState() === "connected" ? true : null),
    async () => TodoList.fromItems(await rpc.list()),
  );

  const assignees = resource(
    () => (linkState() === "connected" && tasks()?.selected() ? assigneeSearch() : null),
    async (query) => {
      const trimmed = query.trim();
      const page = await listUsers(trimmed ? { query: trimmed, limit: 20 } : { limit: 20 });

      return page.users;
    },
  );

  onEvent((event) => {
    const list = tasks();

    if (list) {
      tasks.mutate(list.applyEvent(event));
    }
  });

  const addTask = async () => {
    const trimmed = title().trim();
    const trimmedDesc = description().trim();

    if (!trimmed || busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      const created = await rpc.create(trimmed, trimmedDesc.length > 0 ? trimmedDesc : undefined);
      const list = tasks();

      if (list) {
        tasks.mutate(list.upsert(created));
      }

      title.set("");
      description.set("");
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const toggleTask = async (todo: Todo) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      const updated = await rpc.complete(todo.id, !todo.completed);
      const list = tasks();

      if (list) {
        tasks.mutate(list.upsert(updated));
      }
    } catch (err: unknown) {
      if (isNotFoundError(err)) {
        const list = tasks();

        if (list) {
          tasks.mutate(list.remove(todo.id));
        }
      }

      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const selectTask = async (todo: Todo) => {
    if (linkState() !== "connected") {
      return;
    }

    error.set(null);

    const list = tasks();

    if (list) {
      tasks.mutate(list.select(todo));
    }

    try {
      const fetched = await rpc.get(todo.id);
      const latest = tasks();

      if (latest && latest.selected()?.id === todo.id) {
        tasks.mutate(latest.select(fetched));
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    }
  };

  const closeInspector = () => {
    const list = tasks();

    if (list) {
      tasks.mutate(list.select(null));
    }
  };

  const deleteTask = async (todo: Todo) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      await rpc.delete(todo.id);
      const list = tasks();

      if (list) {
        tasks.mutate(list.remove(todo.id));
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const assignTask = async (todo: Todo, assigneeId: string) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      const updated = await rpc.assign(todo.id, assigneeId);
      const list = tasks();

      if (list) {
        tasks.mutate(list.select(updated));
      }
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const items = () => tasks()?.ordered() ?? [];
  const selected = () => tasks()?.selected() ?? null;
  const completedCount = () => items().filter((item) => item.completed).length;
  const activeCount = () => items().length - completedCount();
  const progressPct = () =>
    items().length === 0 ? 0 : Math.round((completedCount() / items().length) * 100);
  const isDisconnected = () => linkState() !== "connected";
  const hasSelection = computed(() => selected() !== null);

  const visibleItems = () => {
    const mode = filterMode();

    if (mode === "active") {
      return items().filter((item) => !item.completed);
    }

    if (mode === "completed") {
      return items().filter((item) => item.completed);
    }

    return items();
  };

  const referencedUserIds = () => {
    const ids = new Set<string>();

    for (const item of items()) {
      if (item.created_by) {
        ids.add(item.created_by);
      }

      if (item.assignee_id) {
        ids.add(item.assignee_id);
      }
    }

    return Array.from(ids);
  };

  const users = useUsers(referencedUserIds);

  const userProfile = (id: string | null | undefined) => (id ? (users()[id] ?? null) : null);

  const userName = (id: string | null | undefined) => {
    if (!id) {
      return null;
    }

    return users()[id]?.displayName ?? id;
  };

  const mainPane = (
    <View class="flex-1 min-w-0 bg-card">
      <View class="px-5 pt-4 pb-3 gap-3 border-b border-border/60 terminal:px-2 terminal:pt-0 terminal:pb-1 terminal:gap-1">
        <View class="flex-row items-center justify-between gap-3 flex-wrap terminal:gap-1">
          <Tabs
            value={filterMode()}
            onChange={({ value }) => filterMode.set(value as FilterMode)}
          >
            <TabsList size="xs" accessibilityLabel="Filter tasks">
              <TabsTrigger value="all">
                <Text class="text-xs font-medium">All ({items().length})</Text>
              </TabsTrigger>
              <TabsTrigger value="active">
                <Text class="text-xs font-medium">Active ({activeCount()})</Text>
              </TabsTrigger>
              <TabsTrigger value="completed">
                <Text class="text-xs font-medium">Done ({completedCount()})</Text>
              </TabsTrigger>
            </TabsList>
          </Tabs>

          <View class="flex-row items-center gap-2.5 terminal:gap-1">
            {isDisconnected() && <Badge variant="outline">Offline</Badge>}
            {items().length > 0 && (
              <View class="flex-row items-center gap-2 terminal:gap-1">
                <View class="w-24 terminal:w-16">
                  <Progress value={progressPct()} />
                </View>
                <Text class="text-xs font-mono text-muted-foreground tabular-nums">
                  {completedCount()}/{items().length}
                </Text>
              </View>
            )}
          </View>
        </View>

        <View class="rounded-xl border border-border bg-muted/75 px-3.5 py-2 gap-2 terminal:px-1 terminal:py-0 terminal:gap-0">
          <View class="flex-row items-center gap-2 terminal:gap-1">
            {!isTerminal && <Icon name="plus" size="sm" class="text-foreground/70" />}
            <Input
              value={title()}
              variant="unstyled"
              size="sm"
              disabled={busy() || isDisconnected()}
              onChange={({ value }) => title.set(value)}
              onSubmit={() => void addTask()}
              placeholder="Add a task..."
              accessibilityLabel="New task title"
              class="flex-1 text-sm"
            />
            {title().trim().length > 0 && (
              <Button
                size="xs"
                loading={busy()}
                disabled={busy() || isDisconnected()}
                onPress={() => void addTask()}
              >
                Add
              </Button>
            )}
          </View>

          {(!isTerminal || title().trim().length > 0 || description().trim().length > 0) && (
            <View class="pl-6 pb-0.5 border-t border-border/50 pt-2 terminal:pl-0 terminal:pt-0 terminal:pb-0">
              <Textarea
                value={description()}
                variant="unstyled"
                size="sm"
                disabled={busy() || isDisconnected()}
                onChange={({ value }) => description.set(value)}
                placeholder="Add details or acceptance criteria..."
                accessibilityLabel="Task description"
                class="max-h-32 text-sm text-muted-foreground"
              />
            </View>
          )}
        </View>
      </View>

      {error() !== null && (
        <View class="px-5 pt-3">
          <Alert variant="destructive" icon="octagon-x">
            <AlertDescription>{error()}</AlertDescription>
          </Alert>
        </View>
      )}

      {tasks.error() !== undefined && (
        <View class="px-5 pt-3">
          <Alert variant="destructive" icon="octagon-x">
            <AlertDescription>Couldn’t load tasks: {formatError(tasks.error())}</AlertDescription>
          </Alert>
        </View>
      )}

      {!tasks() && (tasks.loading() || isDisconnected()) ? (
        <TodoSkeleton />
      ) : items().length === 0 ? (
        <Empty class="flex-1">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Icon name="circle-check" />
            </EmptyMedia>
            <EmptyTitle>All clear</EmptyTitle>
            <EmptyDescription>Add your first task above to get started.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : visibleItems().length === 0 ? (
        <Empty class="flex-1">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Icon name="circle-check" />
            </EmptyMedia>
            <EmptyTitle>No {filterMode()} tasks</EmptyTitle>
            <EmptyDescription>Switch filters to view other tasks.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <List
          each={visibleItems()}
          keyExtractor={(item) => item.id}
          estimatedItemSize={48}
          class="flex-1"
          contentClass="px-4 py-3 gap-0.5 terminal:px-1 terminal:py-0 terminal:gap-0"
        >
          {(todo) => {
            const isSelected = () => selected()?.id === todo().id;
            const assignee = () => userProfile(todo().assignee_id);

            return (
              <View class="py-0.5 terminal:py-0">
                <View
                  role="button"
                  accessibilityLabel={todo().title}
                  accessibilityState={{ selected: isSelected() }}
                  onPress={() => void selectTask(todo())}
                  class={`group flex-row items-center gap-3 px-3.5 py-2.5 rounded-xl border transition-colors duration-150 terminal:gap-1 terminal:px-2 terminal:py-0 terminal:rounded-none terminal:border-0 ${
                    isSelected()
                      ? "bg-accent/80 border-border/90"
                      : "border-transparent hover:bg-muted/45"
                  }`}
                >
                  <Checkbox
                    checked={todo().completed}
                    disabled={busy() || isDisconnected()}
                    onChange={() => void toggleTask(todo())}
                    accessibilityLabel={`Mark ${todo().title} ${
                      todo().completed ? "incomplete" : "complete"
                    }`}
                  />

                  <Text
                    class={`flex-1 min-w-0 truncate text-sm ${
                      todo().completed
                        ? "line-through text-muted-foreground"
                        : "text-foreground"
                    }`}
                  >
                    {todo().title}
                  </Text>

                  {todo().assignee_id && (
                    <View class="flex-row items-center gap-1.5 shrink-0 terminal:gap-1">
                      {!isTerminal && (
                        <Avatar
                          size="xs"
                          name={userName(todo().assignee_id) ?? "?"}
                          fallbackClass={
                            assignee()?.kind === "agent"
                              ? "bg-primary/15 text-primary"
                              : undefined
                          }
                        >
                          {assignee()?.kind === "agent" && <AvatarBadge class="bg-primary" />}
                        </Avatar>
                      )}
                      <Text class="text-xs text-muted-foreground hidden sm:flex terminal:flex">
                        {userName(todo().assignee_id)}
                      </Text>
                    </View>
                  )}

                  {!isTerminal && (
                    <Button
                      variant="ghost"
                      size="xs"
                      icon="trash-2"
                      iconOnly
                      disabled={busy() || isDisconnected()}
                      onPress={() => void deleteTask(todo())}
                      tooltip="Delete task"
                      accessibilityLabel={`Delete ${todo().title}`}
                      class="size-7 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-destructive"
                    />
                  )}
                </View>
              </View>
            );
          }}
        </List>
      )}
    </View>
  );

  const inspectorPane = () => {
    const task = selected()!;

    return (
      <View class="flex-1 bg-card">
        <View class="h-11 flex-row items-center justify-between gap-2 px-4 border-b border-border terminal:h-auto terminal:px-2 terminal:py-0 terminal:gap-1">
          <View class="flex-row items-center gap-2 terminal:gap-1">
            {compact() && (
              <Button
                variant="ghost"
                size="xs"
                icon="chevron-left"
                onPress={closeInspector}
              >
                Tasks
              </Button>
            )}
            <Text class="text-sm font-semibold text-foreground">Task details</Text>
          </View>

          <Button
            variant="ghost"
            size="xs"
            icon={isTerminal ? undefined : "x"}
            iconOnly={!isTerminal}
            onPress={closeInspector}
            tooltip="Close details"
            accessibilityLabel="Close task details"
            class="terminal:px-0"
          >
            {isTerminal ? <Text class="text-xs">×</Text> : undefined}
          </Button>
        </View>

        <Scroll class="flex-1" contentClass="p-5 gap-5 terminal:p-2 terminal:gap-2">
          <View class="gap-3">
            <View class="flex-row items-start gap-3">
              <View class="pt-0.5">
                <Checkbox
                  checked={task.completed}
                  disabled={busy() || isDisconnected()}
                  onChange={() => void toggleTask(task)}
                  accessibilityLabel="Toggle task completion"
                />
              </View>
              <Text
                class={`flex-1 text-base font-semibold leading-snug ${
                  task.completed ? "line-through text-muted-foreground" : "text-foreground"
                }`}
              >
                {task.title}
              </Text>
            </View>

            <View class="flex-row items-center gap-2">
              <Badge variant={task.completed ? "secondary" : "outline"}>
                {task.completed ? "Completed" : "Open"}
              </Badge>
              <Button
                variant="ghost"
                size="xs"
                icon="trash-2"
                disabled={busy() || isDisconnected()}
                onPress={() => void deleteTask(task)}
                class="ml-auto text-muted-foreground hover:text-destructive"
              >
                Delete
              </Button>
            </View>

            {task.description && (
              <View class="rounded-lg border border-border/60 bg-background/40 px-3 py-2.5">
                <Text class="text-sm leading-relaxed text-muted-foreground">
                  {task.description}
                </Text>
              </View>
            )}
          </View>

          <Separator />

          <View class="gap-2.5">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
                Assignee
              </Text>
              {task.assignee_id && (
                <Button
                  variant="ghost"
                  size="xs"
                  disabled={busy() || isDisconnected()}
                  onPress={() => void assignTask(task, "")}
                >
                  Unassign
                </Button>
              )}
            </View>

            <InputGroup size="sm">
              <InputGroupAddon align="inlineStart">
                <Icon name="search" />
              </InputGroupAddon>
              <Input
                value={assigneeSearch()}
                disabled={busy() || isDisconnected()}
                onChange={({ value }) => assigneeSearch.set(value)}
                placeholder="Search people or agents..."
                accessibilityLabel="Search users to assign"
              />
            </InputGroup>

            <View class="rounded-lg border border-border bg-background/40 p-1 gap-0.5 max-h-48">
              {assignees.loading() && (assignees() ?? []).length === 0 ? (
                <View class="flex-row items-center gap-2 px-2.5 py-2">
                  <Spinner size="xs" />
                  <Text class="text-xs text-muted-foreground">Loading roster...</Text>
                </View>
              ) : (assignees() ?? []).length === 0 ? (
                <Text class="text-xs text-muted-foreground px-2.5 py-2">No matching users</Text>
              ) : (
                (assignees() ?? []).map((user) => {
                  const isAssigned = task.assignee_id === user.id;

                  return (
                    <View
                      role="button"
                      onPress={() => void assignTask(task, isAssigned ? "" : user.id)}
                      class={`flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-md transition-colors ${
                        isAssigned ? "bg-accent" : "hover:bg-accent/50"
                      }`}
                    >
                      <View class="flex-row items-center gap-2 min-w-0">
                        <Avatar
                          size="xs"
                          name={user.displayName}
                          fallbackClass={
                            user.kind === "agent" ? "bg-primary/15 text-primary" : undefined
                          }
                        >
                          {user.kind === "agent" && <AvatarBadge class="bg-primary" />}
                        </Avatar>
                        <Text class="text-sm text-foreground truncate">{user.displayName}</Text>
                        {user.kind === "agent" && <Badge variant="outline">Agent</Badge>}
                      </View>
                      {isAssigned && <Icon name="check" size="sm" class="text-primary" />}
                    </View>
                  );
                })
              )}
            </View>
          </View>

          <Separator />

          <DescriptionList size="sm">
            <DescriptionItem>
              <DescriptionTerm>Author</DescriptionTerm>
              <DescriptionDetails>{userName(task.created_by) ?? "—"}</DescriptionDetails>
            </DescriptionItem>
            <DescriptionItem>
              <DescriptionTerm>Created</DescriptionTerm>
              <DescriptionDetails>{formatShortDate(task.created_at)}</DescriptionDetails>
            </DescriptionItem>
            <DescriptionItem>
              <DescriptionTerm>Updated</DescriptionTerm>
              <DescriptionDetails>{formatShortDate(task.updated_at)}</DescriptionDetails>
            </DescriptionItem>
            <DescriptionItem>
              <DescriptionTerm>Revision</DescriptionTerm>
              <DescriptionDetails>r{task.revision}</DescriptionDetails>
            </DescriptionItem>
          </DescriptionList>
        </Scroll>
      </View>
    );
  };

  return (
    <View class="flex-1 bg-card">
      {!hasSelection() ? (
        mainPane
      ) : compact() ? (
        inspectorPane()
      ) : (
        <ResizablePanelGroup axis="horizontal" class="flex-1">
          <ResizablePanel minSize={isTerminal ? 200 : 300}>{mainPane}</ResizablePanel>
          <ResizablePanel
            preferredSize={isTerminal ? 240 : inspectorWidth()}
            minSize={isTerminal ? 192 : 280}
            maxSize={480}
            fixed
            onResize={({ size }) => inspectorWidth.set(size)}
          >
            {inspectorPane()}
          </ResizablePanel>
        </ResizablePanelGroup>
      )}
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <App />
  </CanopyProvider>
));
