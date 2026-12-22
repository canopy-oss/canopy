import {
  horizontalSizeClass,
  List,
  mount,
  platform,
  resource,
  signal,
  Text,
  untracked,
  View,
} from "nsh";
import {
  type ColumnVisibility,
  createNavStack,
  NavPage,
  NavStack,
  SplitView,
} from "nsh/base";
import {
  Alert,
  AlertDescription,
  Badge,
  Button,
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Field,
  FieldGroup,
  FieldLabel,
  Icon,
  Input,
  InputGroup,
  InputGroupAddon,
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemTitle,
  Separator,
  Spinner,
} from "nsh-longbridge";
import { CanopyProvider, PluginSurface, useCanopy } from "@canopy/plugin-sdk/client";
import type WorkspaceService from "./service";
import type { WorkspaceEntry } from "./service";
import { formatError, shortPluginTag, WorkspaceList } from "./workspace";

function App() {
  const { rpc, linkState, onEvent } = useCanopy<WorkspaceService>();
  const selectedPluginIdx = signal(0);
  const filter = signal("");
  const createOpen = signal(false);
  const newName = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);
  const visibility = signal<ColumnVisibility>("all");
  const sidebarNav = createNavStack(["list"]);
  const detailNav = createNavStack(["detail"]);
  const compact = () => horizontalSizeClass() === "compact";
  const isIos = platform.os === "ios";

  const allowed = resource(
    () => (linkState() === "connected" ? true : null),
    async () => (await rpc.allowed_workspace_plugins()) ?? [],
    { initialValue: [] },
  );

  const workspace = resource(
    () => (linkState() === "connected" ? true : null),
    async (): Promise<WorkspaceList> => {
      const previousActiveId = untracked(() => workspace())?.activeId ?? null;
      const items = await rpc.list_workspaces();

      return WorkspaceList.fromEntries(items ?? [], previousActiveId);
    },
  );

  onEvent((event) => {
    const list = workspace();

    if (list) {
      workspace.mutate(list.applyEvent(event));
    }
  });

  const openEntry = (entry: WorkspaceEntry) => {
    const list = workspace();

    if (list) {
      workspace.mutate(list.upsert(entry).select(entry.plugin.instance_id));
    }

    error.set(null);

    if (compact()) {
      visibility.set("detailOnly");
    }
  };

  const openCreateDialog = () => {
    newName.set("");
    error.set(null);
    createOpen.set(true);
  };

  const createEntry = async () => {
    const title = newName().trim();
    const plugins = allowed();

    if (!title || busy() || linkState() !== "connected" || plugins.length === 0) {
      return;
    }

    const plugin = plugins[selectedPluginIdx() % plugins.length];
    busy.set(true);
    error.set(null);

    try {
      const created = await rpc.create(title, plugin.name, plugin.version);

      newName.set("");
      createOpen.set(false);
      openEntry(created);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const deleteEntry = async (entry: WorkspaceEntry) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      await rpc.delete(entry.plugin.instance_id);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const entries = () => workspace()?.ordered() ?? [];
  const activeId = () => workspace()?.activeId ?? null;
  const activeEntry = () => workspace()?.active() ?? null;
  const isDisconnected = () => linkState() !== "connected";
  const canCreate = () => !busy() && !isDisconnected() && allowed().length > 0;

  const filteredEntries = () => {
    const q = filter().trim().toLowerCase();

    if (!q) {
      return entries();
    }

    return entries().filter(
      (entry) =>
        entry.name.toLowerCase().includes(q) ||
        entry.plugin.name.toLowerCase().includes(q),
    );
  };

  return (
    <View class="flex-1 bg-background">
      <SplitView
        class="flex-1 bg-background"
        columnVisibility={visibility()}
        sidebarWidth={{ min: 200, ideal: 288, max: 420 }}
        onColumnVisibilityChange={({ columnVisibility }) => visibility.set(columnVisibility)}
        sidebar={
          <NavStack state={sidebarNav}>
            {() => (
              <NavPage title="Workspaces">
                <View class="flex-1 bg-card border-r border-border p-3 gap-3">
                  <Item size="xs" class="px-1">
                    <ItemContent>
                      <ItemTitle>
                        WORKSPACES
                        <Badge variant="secondary">{String(entries().length)}</Badge>
                        {isDisconnected() && <Badge variant="outline">Disconnected</Badge>}
                      </ItemTitle>
                    </ItemContent>
                    <ItemActions>
                      <Button
                        size="xs"
                        icon="plus"
                        iconOnly
                        disabled={!canCreate()}
                        onPress={openCreateDialog}
                        accessibilityLabel="Create workspace"
                      />
                    </ItemActions>
                  </Item>

                  <InputGroup size="sm">
                    <InputGroupAddon align="inlineStart">
                      <Icon name="search" />
                    </InputGroupAddon>
                    <Input
                      value={filter()}
                      onChange={({ value }) => filter.set(value)}
                      placeholder="Filter spaces..."
                      accessibilityLabel="Filter workspaces"
                    />
                  </InputGroup>

                  {error() !== null && (
                    <Alert variant="destructive" icon="octagon-x">
                      <AlertDescription>{error()}</AlertDescription>
                    </Alert>
                  )}

                  {workspace.error() !== undefined && (
                    <Alert variant="destructive" icon="octagon-x">
                      <AlertDescription>
                        Couldn’t load spaces: {formatError(workspace.error())}
                      </AlertDescription>
                    </Alert>
                  )}

                  {!workspace() && (workspace.loading() || isDisconnected()) && (
                    <Item size="sm">
                      <Spinner size="xs" />
                      <ItemDescription>
                        {isDisconnected() ? "Waiting for connection..." : "Loading spaces..."}
                      </ItemDescription>
                    </Item>
                  )}

                  {workspace() !== undefined && workspace()!.isEmpty() && (
                    <Empty class="flex-none p-4 border">
                      <EmptyHeader>
                        <EmptyTitle>No spaces yet</EmptyTitle>
                        <EmptyDescription>Create your first workspace to begin.</EmptyDescription>
                      </EmptyHeader>
                      <EmptyContent>
                        <Button
                          size="sm"
                          icon="plus"
                          disabled={!canCreate()}
                          onPress={openCreateDialog}
                        >
                          New workspace
                        </Button>
                      </EmptyContent>
                    </Empty>
                  )}

                  {workspace() !== undefined &&
                    !workspace()!.isEmpty() &&
                    filteredEntries().length === 0 && (
                      <Item size="sm">
                        <ItemDescription>No matching spaces.</ItemDescription>
                      </Item>
                    )}

                  <List
                    each={filteredEntries()}
                    keyExtractor={(entry) => entry.plugin.instance_id}
                    estimatedItemSize={44}
                    class="flex-1"
                  >
                    {(entry) => (
                      <Item size="xs" class="px-0 py-0.5">
                        <ItemContent>
                          <Button
                            variant={activeId() === entry().plugin.instance_id ? "secondary" : "ghost"}
                            size="sm"
                            selected={activeId() === entry().plugin.instance_id}
                            onPress={() => openEntry(entry())}
                            class="justify-between"
                          >
                            <Text class="text-sm font-medium text-foreground">
                              # {entry().name}
                            </Text>
                            <Badge variant="outline">{shortPluginTag(entry().plugin.name)}</Badge>
                          </Button>
                        </ItemContent>
                        <ItemActions>
                          <Button
                            variant="ghost"
                            size="xs"
                            icon="x"
                            iconOnly
                            disabled={busy() || isDisconnected()}
                            onPress={() => void deleteEntry(entry())}
                            accessibilityLabel={`Delete ${entry().name}`}
                          />
                        </ItemActions>
                      </Item>
                    )}
                  </List>

                  <Separator />

                  <Button
                    variant="outline"
                    size="sm"
                    icon="plus"
                    disabled={!canCreate()}
                    onPress={openCreateDialog}
                  >
                    Create workspace
                  </Button>
                </View>
              </NavPage>
            )}
          </NavStack>
        }
        detail={
          <NavStack state={detailNav}>
            {() => (
              <NavPage title={activeEntry()?.name ?? "Workspace"}>
                <View class="flex-1 bg-background">
                  {!isIos && compact() && (
                    <Item size="xs" class="border-b border-border bg-card">
                      <Button
                        variant="ghost"
                        size="xs"
                        icon="chevron-left"
                        onPress={() => visibility.set("all")}
                      >
                        Workspaces
                      </Button>
                      {activeEntry() && <ItemTitle>{activeEntry()!.name}</ItemTitle>}
                    </Item>
                  )}

                  {activeEntry() ? (
                    <PluginSurface
                      instanceId={activeEntry()!.plugin.instance_id}
                      name={activeEntry()!.plugin.name}
                      version={activeEntry()!.plugin.version}
                      class="flex-1"
                    />
                  ) : (
                    <Empty>
                      <EmptyHeader>
                        <EmptyMedia variant="icon">
                          <Icon name="layout-dashboard" />
                        </EmptyMedia>
                        <EmptyTitle>No workspace selected</EmptyTitle>
                        <EmptyDescription>
                          Choose a space from the sidebar or create a new one to get started.
                        </EmptyDescription>
                      </EmptyHeader>
                      <EmptyContent>
                        <Button icon="plus" disabled={!canCreate()} onPress={openCreateDialog}>
                          Create workspace
                        </Button>
                      </EmptyContent>
                    </Empty>
                  )}
                </View>
              </NavPage>
            )}
          </NavStack>
        }
      />

      <Dialog open={createOpen()} onOpenChange={({ open }) => createOpen.set(open)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Create workspace</DialogTitle>
            <DialogDescription>
              Mount a new isolated plugin space in your sidebar.
            </DialogDescription>
          </DialogHeader>

          <FieldGroup>
            <Field>
              <FieldLabel>Workspace name</FieldLabel>
              <Input
                value={newName()}
                disabled={busy() || isDisconnected()}
                onChange={({ value }) => newName.set(value)}
                onSubmit={() => void createEntry()}
                placeholder="e.g. Sprint Planning"
                accessibilityLabel="Workspace name"
              />
            </Field>

            <Field>
              <FieldLabel>Plugin template</FieldLabel>
              {allowed().map((plugin, idx) => {
                const isSelected = selectedPluginIdx() % Math.max(allowed().length, 1) === idx;

                return (
                  <Button
                    variant={isSelected ? "secondary" : "outline"}
                    selected={isSelected}
                    onPress={() => selectedPluginIdx.set(idx)}
                    class="h-auto py-2.5 px-3.5 justify-between"
                  >
                    <Item size="xs" class="p-0">
                      <ItemContent>
                        <ItemTitle>{plugin.label ?? plugin.name}</ItemTitle>
                        <ItemDescription>{plugin.name}</ItemDescription>
                      </ItemContent>
                    </Item>
                    <Badge variant="outline">v{plugin.version}</Badge>
                  </Button>
                );
              })}
            </Field>

            {error() !== null && (
              <Alert variant="destructive" icon="octagon-x">
                <AlertDescription>{error()}</AlertDescription>
              </Alert>
            )}
          </FieldGroup>

          <DialogFooter>
            <DialogClose>Cancel</DialogClose>
            <Button
              loading={busy()}
              disabled={!newName().trim() || !canCreate()}
              onPress={() => void createEntry()}
            >
              {busy() ? "Creating..." : "Create workspace"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <App />
  </CanopyProvider>
));
