import {
  cleanup,
  effect,
  horizontalSizeClass,
  mount,
  platform,
  resource,
  Scroll,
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
  Skeleton,
} from "nsh-longbridge";
import { CanopyProvider, PluginSurface, useCanopy } from "@canopy-oss/plugin-sdk/client";
import type WorkspaceService from "./service";
import type { WorkspaceEntry, WorkspaceFolder } from "./service";
import {
  CreateSpaceDialog,
  type CreateSpaceSubmission,
} from "./components/CreateSpaceDialog";
import { LucideIcon } from "./icons";
import { formatError, WorkspaceList } from "./workspace";

function SidebarSkeleton() {
  return (
    <View class="gap-2 px-3 py-2">
      {[0, 1, 2, 3].map(() => (
        <View class="flex-row items-center gap-3 px-3 py-2">
          <Skeleton class="h-3.5 flex-1 rounded" />
        </View>
      ))}
    </View>
  );
}

function App() {
  const { rpc, linkState, currentUser, tenant, onEvent, listUsers, setRailHidden } =
    useCanopy<WorkspaceService>();
  const selectedFolderId = signal<string | null>(null);
  const filter = signal("");
  const createOpen = signal(false);
  const createFolderOpen = signal(false);
  const newFolderName = signal("");
  const pendingDelete = signal<
    { kind: "space"; entry: WorkspaceEntry } | { kind: "folder"; folder: WorkspaceFolder } | null
  >(null);
  const collapsedFolders = signal<Record<string, boolean>>({});
  const busy = signal(false);
  const error = signal<string | null>(null);
  const visibility = signal<ColumnVisibility>("all");
  const sidebarNav = createNavStack(["list"]);
  const detailNav = createNavStack(["detail"]);
  const compact = () => horizontalSizeClass() === "compact";
  const isIos = platform.os === "ios";
  const isTerminal = platform.idiom === "terminal";
  let hidRail = false;

  const allowed = resource(
    () => (linkState() === "connected" ? true : null),
    async () => (await rpc.allowed_workspace_plugins()) ?? [],
    { initialValue: [] },
  );

  const workspace = resource(
    () => (linkState() === "connected" ? true : null),
    async (): Promise<WorkspaceList> => {
      const [items, folders] = await Promise.all([
        rpc.list_workspaces(),
        rpc.list_folders(),
      ]);
      const previousActiveId = untracked(() => workspace())?.activeId ?? null;
      const autoSelect = !untracked(() => compact());

      return WorkspaceList.fromState(items ?? [], folders ?? [], previousActiveId, autoSelect);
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

  const openCreateDialog = (folderId: string | null = null) => {
    selectedFolderId.set(folderId);
    error.set(null);
    createOpen.set(true);
  };

  const openCreateFolderDialog = () => {
    newFolderName.set("");
    error.set(null);
    createFolderOpen.set(true);
  };

  const toggleFolder = (folderId: string) => {
    const current = collapsedFolders();
    collapsedFolders.set({ ...current, [folderId]: !current[folderId] });
  };

  const createEntry = async (submission: CreateSpaceSubmission) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      const created = await rpc.create(
        submission.name,
        submission.plugin.name,
        submission.folderId ?? undefined,
        Object.keys(submission.userConfig).length > 0 ? submission.userConfig : undefined,
        submission.access,
      );

      createOpen.set(false);
      openEntry(created);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const createFolder = async () => {
    const name = newFolderName().trim();

    if (!name || busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      const created = await rpc.create_folder(name);
      const list = workspace();

      if (list) {
        workspace.mutate(list.upsertFolder(created));
      }

      newFolderName.set("");
      createFolderOpen.set(false);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const deleteEntry = async (entry: WorkspaceEntry) => {
    if (entry.pinned || busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      await rpc.delete(entry.plugin.instance_id);

      const list = workspace();

      if (list) {
        workspace.mutate(list.remove(entry.plugin.instance_id));
      }

      pendingDelete.set(null);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const deleteFolder = async (folder: WorkspaceFolder) => {
    if (busy() || linkState() !== "connected") {
      return;
    }

    busy.set(true);
    error.set(null);

    try {
      await rpc.delete_folder(folder.id);

      const list = workspace();

      if (list) {
        workspace.mutate(list.removeFolder(folder.id));
      }

      pendingDelete.set(null);
    } catch (err: unknown) {
      error.set(formatError(err));
    } finally {
      busy.set(false);
    }
  };

  const confirmPendingDelete = async () => {
    const target = pendingDelete();

    if (!target) {
      return;
    }

    if (target.kind === "space") {
      await deleteEntry(target.entry);
    } else {
      await deleteFolder(target.folder);
    }
  };

  const entries = () => workspace()?.ordered() ?? [];
  const folders = () => workspace()?.orderedFolders() ?? [];
  const activeId = () => workspace()?.activeId ?? null;
  const activeEntry = () => workspace()?.active() ?? null;
  const isDisconnected = () => linkState() !== "connected";
  const canCreate = () => !busy() && !isDisconnected() && allowed().length > 0;

  effect(() => {
    const shouldHide = compact() && visibility() === "detailOnly";

    if (shouldHide !== hidRail) {
      hidRail = shouldHide;
      void setRailHidden(shouldHide);
    }
  });

  cleanup(() => {
    if (hidRail) {
      hidRail = false;
      void setRailHidden(false);
    }
  });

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

  const folderIdSet = () => new Set(folders().map((f) => f.id));

  const ungroupedEntries = () => {
    const valid = folderIdSet();

    return filteredEntries().filter((entry) => !entry.folder_id || !valid.has(entry.folder_id));
  };

  const entriesForFolder = (folderId: string) =>
    filteredEntries().filter((entry) => entry.folder_id === folderId);

  const renderSpaceRow = (entry: WorkspaceEntry) => {
    const isSelected = activeId() === entry.plugin.instance_id;

    return (
      <View class="py-0.5 terminal:py-0">
        <View
          class={`group h-9 flex-row items-center gap-2 px-3.5 rounded-full border transition-colors duration-150 terminal:h-auto terminal:px-2 terminal:py-0 terminal:gap-1 terminal:rounded-none terminal:border-0 ${
            isSelected
              ? "bg-accent/85 border-border/90 text-foreground shadow-xs"
              : "border-transparent hover:bg-accent/45 text-muted-foreground hover:text-foreground"
          }`}
        >
          <View
            role="button"
            accessibilityLabel={entry.name}
            accessibilityState={{ selected: isSelected }}
            onPress={() => openEntry(entry)}
            class="flex-1 min-w-0 h-full flex-row items-center terminal:h-auto"
          >
            <Text
              class={`flex-1 min-w-0 truncate text-sm ${
                isSelected
                  ? "font-medium text-foreground"
                  : "text-muted-foreground group-hover:text-foreground"
              }`}
            >
              {isTerminal ? `${isSelected ? "▸ " : "  "}${entry.name}` : entry.name}
            </Text>
          </View>

          {!entry.pinned && (!isTerminal || isSelected) && (
            <Button
              variant="ghost"
              size="xs"
              icon={isTerminal ? undefined : "x"}
              iconOnly={!isTerminal}
              disabled={busy() || isDisconnected()}
              onPress={() => pendingDelete.set({ kind: "space", entry })}
              accessibilityLabel={`Delete ${entry.name}`}
              class="size-5 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-foreground terminal:size-auto terminal:px-0 terminal:opacity-100"
            >
              {isTerminal ? <Text class="text-xs text-muted-foreground">×</Text> : undefined}
            </Button>
          )}
        </View>
      </View>
    );
  };

  return (
    <View class="flex-1 bg-background">
      <SplitView
        class="flex-1 bg-background"
        columnVisibility={visibility()}
        sidebarWidth={
          isTerminal
            ? { min: 144, ideal: 192, max: 256 }
            : { min: 220, ideal: 268, max: 360 }
        }
        onColumnVisibilityChange={({ columnVisibility }) => visibility.set(columnVisibility)}
        sidebar={
          <NavStack state={sidebarNav}>
            {() => (
              <NavPage
                title={tenant()?.name ?? "Canopy"}
                headerClass="bg-background text-foreground tint-primary"
              >
                <View class="flex-1 bg-background border-r border-border terminal:border-r-0">
                  <View class="h-12 flex-row items-center justify-between px-4 border-b border-border/60 terminal:h-auto terminal:px-2 terminal:py-0 terminal:gap-1">
                    <View class="flex-row items-center gap-2 min-w-0 flex-1">
                      <Text class="text-base font-semibold text-foreground tracking-tight truncate">
                        {tenant()?.name ?? "Canopy"}
                      </Text>
                      {isDisconnected() && (
                        <Badge variant="outline">Offline</Badge>
                      )}
                    </View>

                    <View class="flex-row items-center gap-0.5 shrink-0 terminal:gap-1">
                      <Button
                        variant="ghost"
                        size="sm"
                        icon={isTerminal ? undefined : "folder"}
                        iconOnly={!isTerminal}
                        disabled={busy() || isDisconnected()}
                        onPress={openCreateFolderDialog}
                        tooltip="New folder"
                        accessibilityLabel="Create folder"
                        class="size-8 text-foreground/75 hover:text-foreground terminal:size-auto terminal:px-0"
                      >
                        {isTerminal ? <Text class="text-xs text-muted-foreground">+F</Text> : undefined}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        iconOnly={!isTerminal}
                        disabled={!canCreate()}
                        onPress={() => openCreateDialog(null)}
                        tooltip="New space"
                        accessibilityLabel="Create space"
                        class="size-8 text-foreground/80 hover:text-foreground terminal:size-auto terminal:px-0"
                      >
                        {isTerminal ? (
                          <Text class="text-xs text-foreground">+</Text>
                        ) : (
                          <LucideIcon name="squarePen" size={17} class="tint-foreground/80" />
                        )}
                      </Button>
                    </View>
                  </View>

                  <View class="px-3 pt-2.5 pb-2 terminal:px-2 terminal:py-0">
                    <InputGroup size="sm">
                      <InputGroupAddon align="inlineStart">
                        <Icon name="search" />
                      </InputGroupAddon>
                      <Input
                        value={filter()}
                        onChange={({ value }) => filter.set(value)}
                        placeholder="Filter..."
                        accessibilityLabel="Filter spaces"
                      />
                      {filter().length > 0 && (
                        <InputGroupAddon align="inlineEnd">
                          <Button
                            variant="ghost"
                            size="xs"
                            icon={isTerminal ? undefined : "x"}
                            iconOnly={!isTerminal}
                            onPress={() => filter.set("")}
                            accessibilityLabel="Clear filter"
                            class="size-5 terminal:size-auto terminal:px-0"
                          >
                            {isTerminal ? <Text class="text-xs">×</Text> : undefined}
                          </Button>
                        </InputGroupAddon>
                      )}
                    </InputGroup>
                  </View>

                  {error() !== null && (
                    <View class="px-3 pb-2">
                      <Alert variant="destructive" icon="octagon-x">
                        <AlertDescription>{error()}</AlertDescription>
                      </Alert>
                    </View>
                  )}

                  {workspace.error() !== undefined && (
                    <View class="px-3 pb-2">
                      <Alert variant="destructive" icon="octagon-x">
                        <AlertDescription>
                          Couldn’t load spaces: {formatError(workspace.error())}
                        </AlertDescription>
                      </Alert>
                    </View>
                  )}

                  {!workspace() && (workspace.loading() || isDisconnected()) && (
                    <SidebarSkeleton />
                  )}

                  {workspace() !== undefined && workspace()!.isEmpty() && (
                    <Empty class="flex-none mx-3 my-2 p-4 border rounded-xl">
                      <EmptyHeader>
                        <EmptyTitle>No spaces yet</EmptyTitle>
                        <EmptyDescription>
                          Create your first channel or tool space.
                        </EmptyDescription>
                      </EmptyHeader>
                      <EmptyContent>
                        <Button
                          size="sm"
                          icon="plus"
                          disabled={!canCreate()}
                          onPress={() => openCreateDialog(null)}
                        >
                          New space
                        </Button>
                      </EmptyContent>
                    </Empty>
                  )}

                  {workspace() !== undefined &&
                    !workspace()!.isEmpty() &&
                    filter().trim().length > 0 &&
                    filteredEntries().length === 0 && (
                      <View class="px-4 py-6 items-center">
                        <Text class="text-xs text-muted-foreground">
                          No matching spaces
                        </Text>
                      </View>
                    )}

                  {workspace() !== undefined && !workspace()!.isEmpty() && (
                    <Scroll
                      class="flex-1"
                      contentClass="px-3 py-1 gap-0.5 terminal:px-0 terminal:py-0 terminal:gap-0"
                    >
                      {ungroupedEntries().map(renderSpaceRow)}

                      {folders().map((folder) => {
                        const items = entriesForFolder(folder.id);
                        const isFiltering = filter().trim().length > 0;
                        const isCollapsed = !isFiltering && Boolean(collapsedFolders()[folder.id]);

                        if (isFiltering && items.length === 0) {
                          return null;
                        }

                        return (
                          <View class="pt-3 gap-0.5 terminal:pt-3 terminal:gap-0">
                            <View class="group flex-row items-center gap-1 px-2.5 py-1 rounded-md hover:bg-accent/30 transition-colors terminal:px-2 terminal:py-0">
                              <View
                                role="button"
                                accessibilityLabel={`Toggle ${folder.name} folder`}
                                accessibilityState={{ expanded: !isCollapsed }}
                                onPress={() => toggleFolder(folder.id)}
                                class="flex-1 min-w-0 flex-row items-center gap-1.5"
                              >
                                <Icon
                                  name={isCollapsed ? "chevron-right" : "chevron-down"}
                                  size="xs"
                                  class="text-muted-foreground shrink-0"
                                />
                                <Text class="text-xs font-medium text-muted-foreground truncate">
                                  {folder.name}
                                </Text>
                                {isCollapsed && items.length > 0 && (
                                  <Text class="text-xs font-mono text-muted-foreground/70 tabular-nums">
                                    {String(items.length)}
                                  </Text>
                                )}
                              </View>

                              <Button
                                variant="ghost"
                                size="xs"
                                icon={isTerminal ? undefined : "plus"}
                                iconOnly={!isTerminal}
                                disabled={!canCreate()}
                                onPress={() => openCreateDialog(folder.id)}
                                tooltip={`Add space to ${folder.name}`}
                                accessibilityLabel={`Add space to ${folder.name}`}
                                class="size-5 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-foreground terminal:hidden"
                              />
                              <Button
                                variant="ghost"
                                size="xs"
                                icon={isTerminal ? undefined : "x"}
                                iconOnly={!isTerminal}
                                disabled={busy() || isDisconnected()}
                                onPress={() => pendingDelete.set({ kind: "folder", folder })}
                                tooltip={`Delete ${folder.name}`}
                                accessibilityLabel={`Delete ${folder.name}`}
                                class="size-5 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-foreground terminal:hidden"
                              />
                            </View>

                            {!isCollapsed && items.map(renderSpaceRow)}
                          </View>
                        );
                      })}
                    </Scroll>
                  )}
                </View>
              </NavPage>
            )}
          </NavStack>
        }
        detail={
          <NavStack state={detailNav}>
            {() => (
              <NavPage
                title={activeEntry()?.name ?? "Workspace"}
                headerClass="bg-card text-foreground tint-primary"
              >
                <View class="flex-1 bg-card">
                  {!isIos && compact() && (
                    <View class="h-12 flex-row items-center gap-2 px-2 border-b border-border bg-card terminal:h-auto terminal:py-0 terminal:gap-1">
                      <Button
                        variant="ghost"
                        size="xs"
                        icon="chevron-left"
                        onPress={() => visibility.set("all")}
                      >
                        {tenant()?.name ?? "Spaces"}
                      </Button>
                      {activeEntry() && (
                        <Text class="text-base font-semibold text-foreground truncate">
                          {activeEntry()!.name}
                        </Text>
                      )}
                    </View>
                  )}

                  {!isIos && !compact() && activeEntry() && (
                    <View class="h-12 flex-row items-center px-4 bg-card terminal:h-auto terminal:px-2 terminal:py-0">
                      <Text class="text-base font-semibold text-foreground truncate">
                        {activeEntry()!.name}
                      </Text>
                    </View>
                  )}

                  {activeEntry() ? (
                    <PluginSurface
                      instanceId={activeEntry()!.plugin.instance_id}
                      name={activeEntry()!.plugin.name}
                      class="flex-1"
                    />
                  ) : (
                    <Empty class="flex-1">
                      <EmptyHeader>
                        <EmptyMedia variant="icon">
                          <Icon name="layout-dashboard" />
                        </EmptyMedia>
                        <EmptyTitle>No space selected</EmptyTitle>
                        <EmptyDescription>
                          Choose a space from the sidebar or create a new one to get started.
                        </EmptyDescription>
                      </EmptyHeader>
                      <EmptyContent>
                        <Button
                          icon="plus"
                          disabled={!canCreate()}
                          onPress={() => openCreateDialog(null)}
                        >
                          New space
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

      <CreateSpaceDialog
        open={createOpen}
        onOpenChange={(open) => createOpen.set(open)}
        allowed={allowed}
        folders={folders}
        initialFolderId={selectedFolderId}
        tenantName={() => tenant()?.name ?? "this workspace"}
        currentUserId={() => currentUser()?.id ?? null}
        busy={busy}
        disabled={isDisconnected}
        error={error}
        listUsers={listUsers}
        onCreate={createEntry}
      />

      <Dialog open={createFolderOpen()} onOpenChange={({ open }) => createFolderOpen.set(open)}>
        <DialogContent class="max-w-sm">
          <DialogHeader>
            <DialogTitle>New folder</DialogTitle>
            <DialogDescription>
              Group related channels and tools in a collapsible sidebar section.
            </DialogDescription>
          </DialogHeader>

          <FieldGroup>
            <Field>
              <FieldLabel>Folder name</FieldLabel>
              <Input
                value={newFolderName()}
                disabled={busy() || isDisconnected()}
                onChange={({ value }) => newFolderName.set(value)}
                onSubmit={() => void createFolder()}
                placeholder="e.g. Engineering"
                accessibilityLabel="Folder name"
              />
            </Field>
          </FieldGroup>

          <DialogFooter>
            <DialogClose>Cancel</DialogClose>
            <Button
              loading={busy()}
              disabled={!newFolderName().trim() || busy() || isDisconnected()}
              onPress={() => void createFolder()}
            >
              {busy() ? "Creating..." : "Create folder"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog
        open={pendingDelete() !== null}
        onOpenChange={({ open }) => {
          if (!open && !busy()) {
            pendingDelete.set(null);
          }
        }}
      >
        <DialogContent class="max-w-sm">
          {pendingDelete() !== null && (
            <>
              <DialogHeader>
                <DialogTitle>
                  {pendingDelete()!.kind === "space" ? "Delete space?" : "Delete folder?"}
                </DialogTitle>
                <DialogDescription>
                  {pendingDelete()!.kind === "space"
                    ? `Are you sure you want to delete "${(pendingDelete()! as { kind: "space"; entry: WorkspaceEntry }).entry.name}"? This permanently removes the space and its data.`
                    : `Are you sure you want to delete "${(pendingDelete()! as { kind: "folder"; folder: WorkspaceFolder }).folder.name}"? Spaces inside will be moved to the top level.`}
                </DialogDescription>
              </DialogHeader>

              {error() !== null && (
                <Alert variant="destructive" icon="octagon-x">
                  <AlertDescription>{error()}</AlertDescription>
                </Alert>
              )}

              <DialogFooter>
                <DialogClose disabled={busy()}>Cancel</DialogClose>
                <Button
                  variant="destructive"
                  loading={busy()}
                  disabled={busy() || isDisconnected()}
                  onPress={() => void confirmPendingDelete()}
                >
                  {busy() ? "Deleting..." : "Delete"}
                </Button>
              </DialogFooter>
            </>
          )}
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
