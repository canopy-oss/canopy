import {
  cleanup,
  computed,
  effect,
  horizontalSizeClass,
  mount,
  platform,
  resource,
  signal,
  Text,
  View,
} from "nsh";
import {
  createRichEditor,
  markdown,
  type RichDecoration,
  RichEditor,
  RichEditorPlugin,
  type RichEditorRef,
  StarterKit,
  toggleList,
  toggleMark,
  toggleNode,
  toggleWrap,
} from "nsh/base";
import {
  Alert,
  AlertDescription,
  Avatar,
  AvatarGroup,
  Badge,
  Button,
  Icon,
  Input,
  ResizablePanel,
  ResizablePanelGroup,
  Separator,
  Skeleton,
  Spinner,
  Tooltip,
} from "nsh-longbridge";
import {
  bindRichEditor,
  CanopyProvider,
  peerColorForId,
  useCanopy,
  type RichEditorPeerPresence,
} from "@canopy-oss/plugin-sdk/client";
import {
  AgentStatusStore,
  buildDocTextIndex,
  CommentStore,
  extractAnchorFromSelection,
  formatError,
  resolveAnchorInDoc,
  type ResolvedAnchorRange,
  type SelectionAnchor,
} from "./comments";
import { type CommentFilter, CommentsPanel } from "./components/CommentsPanel";
import { DocIcon } from "./icons";
import { DocumentSchema } from "./schema";
import type DocumentService from "./service";
import type { DocumentComment } from "./service";

const COMMENTS_PAGE_LIMIT = 100;

function initialsFor(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);

  if (parts.length === 0) {
    return "?";
  }

  if (parts.length === 1) {
    return parts[0].slice(0, 2).toUpperCase();
  }

  return `${parts[0][0]}${parts[parts.length - 1][0]}`.toUpperCase();
}

function DocumentSkeleton() {
  return (
    <View class="flex-1 px-8 py-8 gap-4 max-w-3xl w-full self-center">
      <Skeleton class="h-8 w-2/5 rounded-lg" />
      <Skeleton class="h-4 w-full rounded" />
      <Skeleton class="h-4 w-5/6 rounded" />
      <Skeleton class="h-4 w-3/4 rounded" />
    </View>
  );
}

interface ToolbarButtonProps {
  label: string;
  active: () => boolean;
  disabled: () => boolean;
  onPress: () => void;
}

function ToolbarButton(props: ToolbarButtonProps) {
  return (
    <Button
      size="sm"
      variant={props.active() ? "secondary" : "ghost"}
      disabled={props.disabled()}
      onPress={props.onPress}
      class="px-2.5 h-7 terminal:px-1 terminal:h-auto"
    >
      <Text class="text-xs font-medium">{props.label}</Text>
    </Button>
  );
}

function DocumentApp() {
  const { rpc, linkState, currentUser, onEvent, listUsers, useUsers, useLiveObject } =
    useCanopy<DocumentService>();
  const actionError = signal<string | null>(null);
  const commentsOpen = signal(false);
  const commentsPanelWidth = signal(400);
  const commentFilter = signal<CommentFilter>("open");
  const activeCommentId = signal<string | null>(null);
  const draftAnchor = signal<SelectionAnchor | null>(null);
  const lastSelectionAnchor = signal<SelectionAnchor | null>(null);

  let editorRef: RichEditorRef | null = null;
  const compact = () => horizontalSizeClass() === "compact";
  const isTerminal = platform.idiom === "terminal";

  const opened = resource(
    () => (linkState() === "connected" ? true : null),
    async () => await rpc.open_document(),
  );

  const commentsStore = resource(
    () => (linkState() === "connected" ? true : null),
    async () => CommentStore.fromPage(await rpc.list_comments(COMMENTS_PAGE_LIMIT)),
    { initialValue: new CommentStore() },
  );

  const agentStatuses = resource(
    () => (linkState() === "connected" ? true : null),
    async () => AgentStatusStore.fromList(await rpc.list_agent_statuses()),
    { initialValue: new AgentStatusStore() },
  );

  const activeThreadReplies = resource(
    () => (linkState() === "connected" && activeCommentId() ? activeCommentId() : null),
    async (commentId) =>
      CommentStore.fromPage(await rpc.list_comment_thread(commentId, COMMENTS_PAGE_LIMIT)),
  );

  onEvent((event) => {
    switch (event.name) {
      case "document.comment_created":
      case "document.comment_updated": {
        const store = commentsStore() ?? new CommentStore();
        commentsStore.mutate(store.upsert(event.payload));
        break;
      }
      case "document.comment_deleted": {
        const store = commentsStore() ?? new CommentStore();
        commentsStore.mutate(store.remove(event.payload.id));

        if (activeCommentId() === event.payload.id) {
          activeCommentId.set(null);
        }

        break;
      }
      case "document.comment_reply_created":
      case "document.comment_reply_updated": {
        if (event.payload.comment_id && event.payload.comment_id === activeCommentId()) {
          const store = activeThreadReplies();

          if (store) {
            activeThreadReplies.mutate(store.upsert(event.payload));
          }
        }

        break;
      }
      case "document.comment_reply_deleted": {
        if (event.payload.comment_id && event.payload.comment_id === activeCommentId()) {
          const store = activeThreadReplies();

          if (store) {
            activeThreadReplies.mutate(store.remove(event.payload.id));
          }
        }

        break;
      }
      case "document.agent_status_updated": {
        const store = agentStatuses() ?? new AgentStatusStore();
        agentStatuses.mutate(store.upsert(event.payload));
        break;
      }
    }
  });

  const objectId = () => opened()?.objectId ?? null;
  const live = useLiveObject<typeof DocumentSchema.roots, RichEditorPeerPresence>(
    DocumentSchema,
    objectId,
  );

  const presencePlugin = new RichEditorPlugin("live-presence");
  const commentsPlugin = new RichEditorPlugin("doc-comments");
  const crdtUndoPlugin = new RichEditorPlugin("live-undo").captureKeys(
    ["Mod-z", "Mod-Shift-z", "Mod-y"],
    (key) => {
      if (key === "Mod-z") {
        void live.undo();
      } else {
        void live.redo();
      }

      return true;
    },
  );
  crdtUndoPlugin.capturing = true;

  const editor = createRichEditor({
    extensions: [StarterKit.configure({ history: false })],
    plugins: [markdown(), presencePlugin, commentsPlugin, crdtUndoPlugin],
    editable: true,
  });

  cleanup(() => {
    editor.dispose();
    presencePlugin.dispose();
    commentsPlugin.dispose();
    crdtUndoPlugin.dispose();
  });

  const localPeer = computed(() => {
    const user = currentUser();

    if (!user) {
      return null;
    }

    return {
      userId: user.id,
      name: user.displayName,
      color: peerColorForId(user.id),
    };
  });

  const binding = bindRichEditor(editor, {
    live,
    getText: (snap) => snap.body ?? "",
    textTx: (tx) => tx.body,
    presencePluginKey: "live-presence",
    localPeer,
  });

  effect(() => {
    editor.setEditable(live.writable());
  });

  const title = live.useSelector((snap) => snap.meta?.title ?? "Untitled Document");

  const docTextIndex = computed(() => {
    binding.editorRevision();

    return buildDocTextIndex(editor.doc);
  });

  const currentSelectionAnchor = computed<SelectionAnchor | null>(() => {
    binding.editorRevision();
    const sel = editor.selection;

    if (!sel || typeof sel.anchor !== "number" || typeof sel.head !== "number") {
      return null;
    }

    if (sel.anchor === sel.head) {
      return null;
    }

    return extractAnchorFromSelection(docTextIndex(), sel.anchor, sel.head);
  });

  effect(() => {
    const active = currentSelectionAnchor();

    if (active) {
      lastSelectionAnchor.set(active);
    } else if (editor.isFocused) {
      lastSelectionAnchor.set(null);
    }
  });

  const allComments = () => commentsStore()?.ordered() ?? [];
  const openCommentsCount = () => commentsStore()?.openCount() ?? 0;
  const resolvedCommentsCount = () => commentsStore()?.resolvedCount() ?? 0;
  const activeReplies = () => activeThreadReplies()?.ordered() ?? [];

  const resolvedRanges = computed<Map<string, ResolvedAnchorRange>>(() => {
    const index = docTextIndex();
    const map = new Map<string, ResolvedAnchorRange>();

    for (const comment of allComments()) {
      if (comment.status !== "open" || !comment.anchor) {
        continue;
      }

      const range = resolveAnchorInDoc(index, comment.anchor);

      if (range) {
        map.set(comment.id, range);
      }
    }

    return map;
  });

  // Render inline highlights for anchored open comments and any active comment draft.
  effect(() => {
    const ranges = resolvedRanges();
    const selectedId = activeCommentId();
    const draft = draftAnchor();
    const decorations: RichDecoration[] = [];

    for (const [commentId, range] of ranges.entries()) {
      const isSelected = commentId === selectedId;

      decorations.push({
        kind: "inline",
        from: range.from,
        to: range.to,
        attrs: {
          class: isSelected ? "bg-primary/35 rounded-xs" : "bg-primary/20 rounded-xs",
        },
        spec: { commentId },
      });
    }

    if (draft) {
      const resolvedDraft = resolveAnchorInDoc(docTextIndex(), draft) ?? {
        from: draft.from,
        to: draft.to,
      };

      if (resolvedDraft.from < resolvedDraft.to) {
        decorations.push({
          kind: "inline",
          from: resolvedDraft.from,
          to: resolvedDraft.to,
          attrs: {
            class: "bg-primary/25 rounded-xs",
          },
          spec: { draft: true },
        });
      }
    }

    try {
      editor.setDecorations("doc-comments", decorations);
    } catch {
      // Ignore transiently invalid ranges during remote document hydration.
    }
  });

  // Find the narrowest open anchored comment containing the collapsed caret.
  const commentUnderCaret = computed<DocumentComment | null>(() => {
    binding.editorRevision();
    const sel = editor.selection;

    if (!sel || typeof sel.anchor !== "number" || typeof sel.head !== "number") {
      return null;
    }

    if (sel.anchor !== sel.head) {
      return null;
    }

    const pos = sel.head;
    const ranges = resolvedRanges();
    let bestId: string | null = null;
    let bestLen = Infinity;

    for (const [commentId, range] of ranges.entries()) {
      if (pos >= range.from && pos <= range.to) {
        const len = range.to - range.from;

        if (len < bestLen) {
          bestLen = len;
          bestId = commentId;
        }
      }
    }

    return bestId ? (commentsStore()?.get(bestId) ?? null) : null;
  });

  // Clicking inside a highlighted comment span focuses it when the comments panel is open.
  effect(() => {
    const hit = commentUnderCaret();

    if (hit && commentsOpen() && editor.isFocused && !draftAnchor()) {
      activeCommentId.set(hit.id);
    }
  });

  const filteredComments = computed<DocumentComment[]>(() => {
    const filter = commentFilter();
    const ranges = resolvedRanges();
    const list = allComments().filter((c) => c.status === filter);

    if (filter === "open") {
      list.sort((a, b) => {
        const ra = ranges.get(a.id);
        const rb = ranges.get(b.id);

        if (ra && rb && ra.from !== rb.from) {
          return ra.from - rb.from;
        }

        if (ra && !rb) {
          return -1;
        }

        if (!ra && rb) {
          return 1;
        }

        return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
      });
    } else {
      list.sort((a, b) => (a.id > b.id ? -1 : a.id < b.id ? 1 : 0));
    }

    return list;
  });

  const referencedUserIds = () => {
    const ids = new Set<string>();

    const collect = (comment: DocumentComment) => {
      if (comment.author_id) {
        ids.add(comment.author_id);
      }

      if (comment.resolved_by) {
        ids.add(comment.resolved_by);
      }

      for (const uid of comment.mention_ids) {
        ids.add(uid);
      }

      for (const uid of comment.reply_author_ids) {
        ids.add(uid);
      }

      for (const uid of comment.subscribed_agent_ids) {
        ids.add(uid);
      }
    };

    for (const comment of allComments()) {
      collect(comment);
    }

    for (const reply of activeReplies()) {
      collect(reply);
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

  const collaborators = computed(() => {
    const peersMap = live.presence.peers();
    const selfId = currentUser()?.id ?? null;
    const seen = new Map<string, { id: string; name: string; color: string; isSelf: boolean }>();

    const me = currentUser();

    if (me) {
      seen.set(me.id, {
        id: me.id,
        name: me.displayName,
        color: peerColorForId(me.id),
        isSelf: true,
      });
    }

    for (const [peerKey, peer] of Object.entries(peersMap)) {
      if (!peer || typeof peer !== "object") {
        continue;
      }

      const id = typeof peer.userId === "string" && peer.userId.length > 0 ? peer.userId : peerKey;

      if (seen.has(id)) {
        continue;
      }

      seen.set(id, {
        id,
        name: typeof peer.name === "string" && peer.name.length > 0 ? peer.name : "Collaborator",
        color:
          typeof peer.color === "string" && peer.color.length > 0
            ? peer.color
            : peerColorForId(id),
        isSelf: selfId !== null && id === selfId,
      });
    }

    return Array.from(seen.values());
  });

  const isOffline = computed(() => live.status() === "offline" || linkState() !== "connected");

  const stats = computed(() => {
    binding.editorRevision();

    return {
      words: editor.words(),
      chars: editor.characters(),
    };
  });

  const isDisabled = () => !live.writable() || live.status() === "loading";
  const isCommentsDisabled = () => linkState() !== "connected";
  const availableSelection = () => currentSelectionAnchor() ?? lastSelectionAnchor();

  const onTitleChange = (nextTitle: string) => {
    live.transact(
      (tx) => {
        tx.meta.set("title", nextTitle);
      },
      { undoGroup: "doc-title" },
    );
  };

  const runCommand = (cmd: Parameters<typeof editor.run>[0]) => {
    if (isDisabled()) {
      return;
    }

    editor.focus();
    editor.run(cmd);
  };

  const isFormatActive = (name: string, attrs?: Record<string, unknown>) => {
    binding.editorRevision();
    return editor.isActive(name, attrs);
  };

  const handleUndo = async () => {
    actionError.set(null);

    try {
      await live.undo();
    } catch (err) {
      actionError.set(formatError(err));
    }
  };

  const handleRedo = async () => {
    actionError.set(null);

    try {
      await live.redo();
    } catch (err) {
      actionError.set(formatError(err));
    }
  };

  const startCommentOnSelection = (anchor?: SelectionAnchor | null) => {
    const target = anchor ?? availableSelection();

    if (!target || isCommentsDisabled()) {
      return;
    }

    actionError.set(null);
    commentFilter.set("open");
    draftAnchor.set(target);
    commentsOpen.set(true);
  };

  const selectComment = (commentId: string) => {
    activeCommentId.set(commentId);
    commentsOpen.set(true);

    const range = resolvedRanges().get(commentId);

    if (range) {
      editorRef?.scrollToPosition(range.from);
    }
  };

  const handleCreateComment = async (
    anchor: SelectionAnchor,
    body: string,
    mentionIds: string[],
  ) => {
    actionError.set(null);

    try {
      const created = await rpc.create_comment(
        anchor.quote,
        body,
        anchor.prefix,
        anchor.suffix,
        mentionIds,
      );
      const store = commentsStore() ?? new CommentStore();
      commentsStore.mutate(store.upsert(created));
      draftAnchor.set(null);
      lastSelectionAnchor.set(null);
      commentFilter.set("open");
      activeCommentId.set(created.id);
      commentsOpen.set(true);
    } catch (err) {
      actionError.set(formatError(err));
      throw err;
    }
  };

  const handleReplyComment = async (commentId: string, body: string, mentionIds: string[]) => {
    actionError.set(null);

    try {
      const reply = await rpc.reply_comment(commentId, body, mentionIds);
      const replies = activeThreadReplies();

      if (replies && activeCommentId() === commentId) {
        activeThreadReplies.mutate(replies.upsert(reply));
      }
    } catch (err) {
      actionError.set(formatError(err));
      throw err;
    }
  };

  const handleEditComment = async (comment: DocumentComment, nextBody: string) => {
    actionError.set(null);

    try {
      const updated = await rpc.edit_comment(
        comment.id,
        nextBody,
        comment.comment_id ?? undefined,
      );

      if (updated.comment_id) {
        const replies = activeThreadReplies();

        if (replies && activeCommentId() === updated.comment_id) {
          activeThreadReplies.mutate(replies.upsert(updated));
        }
      } else {
        const store = commentsStore() ?? new CommentStore();
        commentsStore.mutate(store.upsert(updated));
      }
    } catch (err) {
      actionError.set(formatError(err));
      throw err;
    }
  };

  const handleDeleteComment = async (comment: DocumentComment) => {
    actionError.set(null);

    try {
      await rpc.delete_comment(comment.id, comment.comment_id ?? undefined);

      if (comment.comment_id) {
        const replies = activeThreadReplies();

        if (replies && activeCommentId() === comment.comment_id) {
          activeThreadReplies.mutate(replies.remove(comment.id));
        }
      } else {
        const store = commentsStore() ?? new CommentStore();
        commentsStore.mutate(store.remove(comment.id));

        if (activeCommentId() === comment.id) {
          activeCommentId.set(null);
        }
      }
    } catch (err) {
      actionError.set(formatError(err));
    }
  };

  const handleResolveComment = async (commentId: string) => {
    actionError.set(null);

    try {
      const updated = await rpc.resolve_comment(commentId);
      const store = commentsStore() ?? new CommentStore();
      commentsStore.mutate(store.upsert(updated));

      if (activeCommentId() === commentId) {
        activeCommentId.set(null);
      }
    } catch (err) {
      actionError.set(formatError(err));
    }
  };

  const handleReopenComment = async (commentId: string) => {
    actionError.set(null);

    try {
      const updated = await rpc.reopen_comment(commentId);
      const store = commentsStore() ?? new CommentStore();
      commentsStore.mutate(store.upsert(updated));
      commentFilter.set("open");
      activeCommentId.set(commentId);
    } catch (err) {
      actionError.set(formatError(err));
    }
  };

  const bubbleMenuContent = () => {
    const selAnchor = currentSelectionAnchor();

    if (selAnchor && !isCommentsDisabled()) {
      return (
        <View class="rounded-lg border border-border bg-popover px-1.5 py-1 shadow-md flex-row items-center gap-1">
          <Button
            size="xs"
            variant="ghost"
            onPress={() => startCommentOnSelection(selAnchor)}
            class="h-6 px-2 gap-1.5"
            testID="doc-bubble-comment-btn"
          >
            <DocIcon name="messageSquarePlus" size={12} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">Comment</Text>
          </Button>
        </View>
      );
    }

    const hitComment = commentUnderCaret();

    if (hitComment && !commentsOpen()) {
      return (
        <View class="rounded-lg border border-primary/40 bg-popover px-1.5 py-1 shadow-md flex-row items-center gap-1">
          <Button
            size="xs"
            variant="ghost"
            onPress={() => selectComment(hitComment.id)}
            class="h-6 px-2 gap-1.5"
            testID="doc-bubble-view-comment-btn"
          >
            <DocIcon name="messageSquare" size={12} class="tint-primary" />
            <Text class="text-xs font-medium text-foreground">View comment</Text>
          </Button>
        </View>
      );
    }

    return undefined;
  };

  const editorPane = (
    <View class="flex-1 min-h-0">
      <RichEditor
        ref={(node) => {
          editorRef = node;
        }}
        editor={editor}
        editable={live.writable()}
        placeholder="Start writing together... Markdown shortcuts (# Heading, - List, **bold**) work as you type."
        class="flex-1"
        classes={{
          root: "flex-1",
          content: "px-8 py-6 max-w-3xl w-full self-center terminal:px-2 terminal:py-1",
          nodes: {
            paragraph: "text-sm leading-relaxed text-foreground my-1.5",
            "heading[level=1]": "text-2xl font-bold text-foreground mt-4 mb-2",
            "heading[level=2]": "text-xl font-semibold text-foreground mt-3.5 mb-1.5",
            "heading[level=3]": "text-lg font-semibold text-foreground mt-3 mb-1",
            blockquote: "border-l-2 border-border pl-3.5 italic text-muted-foreground my-2",
            codeBlock: "bg-muted rounded-lg p-3 font-mono text-xs text-foreground my-2",
            bulletList: "pl-5 my-1.5",
            orderedList: "pl-5 my-1.5",
          },
          marks: {
            bold: "font-bold",
            italic: "italic",
            strike: "line-through",
            code: "bg-muted px-1 py-0.5 rounded font-mono text-xs",
          },
        }}
        bubbleMenu={bubbleMenuContent()}
        bubbleMenuPlacement="top"
        bubbleMenuOffset={8}
        onScroll={() => binding.refreshCarets()}
        onContentSizeChange={() => binding.refreshCarets()}
        contentLayer={
          <View class="relative flex-1">
            {binding.remoteCarets().map((caret) => (
              <View
                style={{
                  position: "absolute",
                  left: caret.x,
                  top: caret.y,
                }}
              >
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    top: -18,
                    backgroundColor: caret.color,
                    paddingHorizontal: 5,
                    paddingVertical: 1,
                    borderRadius: 4,
                  }}
                >
                  <Text
                    class="text-xs font-medium"
                    style={{ color: "#ffffff", fontSize: 10 }}
                  >
                    {caret.name}
                  </Text>
                </View>
                <View
                  style={{
                    width: 2,
                    height: caret.height,
                    backgroundColor: caret.color,
                  }}
                />
              </View>
            ))}
          </View>
        }
        testID="doc-rich-editor"
      />
    </View>
  );

  const commentsNode = () => (
    <CommentsPanel
      comments={filteredComments()}
      openCount={openCommentsCount()}
      resolvedCount={resolvedCommentsCount()}
      filter={commentFilter()}
      activeCommentId={activeCommentId()}
      resolvedRanges={resolvedRanges()}
      activeReplies={activeReplies()}
      repliesLoading={activeThreadReplies.loading()}
      draftAnchor={draftAnchor()}
      agentStatusesByComment={(commentId) =>
        agentStatuses()?.activeForComment(commentId) ?? []
      }
      users={users()}
      currentUserId={currentUser()?.id ?? null}
      disabled={isCommentsDisabled()}
      listUsers={listUsers}
      onFilterChange={(next) => commentFilter.set(next)}
      onSelectComment={selectComment}
      onCreateComment={handleCreateComment}
      onCancelDraft={() => draftAnchor.set(null)}
      onReply={handleReplyComment}
      onEdit={handleEditComment}
      onDelete={handleDeleteComment}
      onResolve={handleResolveComment}
      onReopen={handleReopenComment}
      onClose={() => {
        commentsOpen.set(false);
        draftAnchor.set(null);
      }}
    />
  );

  return (
    <View class="flex-1 bg-background">
      {/* Top header: title, collaborator avatars, sync status, comments toggle, undo/redo */}
      <View class="px-5 py-3 border-b border-border flex-row items-center gap-3 flex-wrap terminal:px-2 terminal:py-0 terminal:gap-1">
        <View class="flex-row items-center gap-2.5 flex-1 min-w-48 terminal:min-w-16 terminal:gap-1">
          {!isTerminal && <Icon name="file" size="md" class="text-muted-foreground shrink-0" />}
          <Input
            variant="unstyled"
            size="lg"
            value={title()}
            onChange={(ev) => onTitleChange(ev.value)}
            readonly={!live.writable()}
            placeholder="Untitled Document"
            class="flex-1 text-lg font-semibold text-foreground"
            testID="doc-title-input"
          />
        </View>

        <View class="flex-row items-center gap-2 shrink-0 terminal:gap-1">
          {/* Active collaborators */}
          {collaborators().length > 0 &&
            (isTerminal ? (
              <View class="flex-row items-center gap-1" testID="doc-collaborators">
                {collaborators().map((peer) => (
                  <Text class="text-xs text-muted-foreground">
                    {peer.isSelf ? `${initialsFor(peer.name)}*` : initialsFor(peer.name)}
                  </Text>
                ))}
              </View>
            ) : (
              <AvatarGroup
                size="md"
                limit={5}
                accessibilityLabel={collaborators()
                  .map((peer) => (peer.isSelf ? `${peer.name} (you)` : peer.name))
                  .join(", ")}
                testID="doc-collaborators"
              >
                {collaborators().map((peer) => {
                  const label = peer.isSelf ? `${peer.name} (you)` : peer.name;

                  return (
                    <Avatar
                      name={peer.name}
                      accessibilityLabel={label}
                      fallbackClass={peer.isSelf ? "bg-primary/15 text-primary" : undefined}
                      tooltip={<Tooltip placement="bottom">{label}</Tooltip>}
                    />
                  );
                })}
              </AvatarGroup>
            ))}

          {isOffline() && (
            <Badge variant="warning" testID="doc-sync-status">
              <Text class="text-xs">Offline</Text>
            </Badge>
          )}

          {!isTerminal && (collaborators().length > 0 || isOffline()) && (
            <Separator orientation="vertical" class="h-4" />
          )}

          <Button
            size="sm"
            variant={commentsOpen() ? "secondary" : "ghost"}
            onPress={() => commentsOpen.update((open) => !open)}
            class="gap-1.5 terminal:px-1"
            testID="doc-comments-toggle"
          >
            {!isTerminal && <DocIcon name="messageSquare" size={13} class="tint-foreground/80" />}
            <Text class="text-xs">
              {openCommentsCount() > 0 ? `Comments (${openCommentsCount()})` : "Comments"}
            </Text>
          </Button>

          {!isTerminal && <Separator orientation="vertical" class="h-4" />}

          <Button
            size="sm"
            variant="ghost"
            disabled={!live.canUndo() || isDisabled()}
            onPress={() => void handleUndo()}
            class="terminal:px-1"
            testID="doc-undo-btn"
          >
            <Text class="text-xs">Undo</Text>
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={!live.canRedo() || isDisabled()}
            onPress={() => void handleRedo()}
            class="terminal:px-1"
            testID="doc-redo-btn"
          >
            <Text class="text-xs">Redo</Text>
          </Button>
        </View>
      </View>

      {/* Rich text formatting toolbar */}
      <View class="px-5 py-1.5 border-b border-border bg-muted/30 flex-row items-center justify-between gap-2 flex-wrap terminal:px-2 terminal:py-0 terminal:gap-1 terminal:bg-transparent">
        <View class="flex-row items-center gap-1 flex-wrap">
          <ToolbarButton
            label="B"
            active={() => isFormatActive("bold")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleMark("bold"))}
          />
          <ToolbarButton
            label="I"
            active={() => isFormatActive("italic")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleMark("italic"))}
          />
          <ToolbarButton
            label="S"
            active={() => isFormatActive("strike")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleMark("strike"))}
          />
          <ToolbarButton
            label={isTerminal ? "`" : "Code"}
            active={() => isFormatActive("code")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleMark("code"))}
          />

          {!isTerminal && <Separator orientation="vertical" class="h-4 mx-1" />}

          <ToolbarButton
            label="H1"
            active={() => isFormatActive("heading", { level: 1 })}
            disabled={isDisabled}
            onPress={() => runCommand(toggleNode("heading", "paragraph", { level: 1 }))}
          />
          <ToolbarButton
            label="H2"
            active={() => isFormatActive("heading", { level: 2 })}
            disabled={isDisabled}
            onPress={() => runCommand(toggleNode("heading", "paragraph", { level: 2 }))}
          />
          <ToolbarButton
            label="H3"
            active={() => isFormatActive("heading", { level: 3 })}
            disabled={isDisabled}
            onPress={() => runCommand(toggleNode("heading", "paragraph", { level: 3 }))}
          />

          {!isTerminal && <Separator orientation="vertical" class="h-4 mx-1" />}

          <ToolbarButton
            label={isTerminal ? "•" : "Bullets"}
            active={() => isFormatActive("bulletList")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleList("bulletList", "listItem"))}
          />
          <ToolbarButton
            label={isTerminal ? "1." : "Numbered"}
            active={() => isFormatActive("orderedList")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleList("orderedList", "listItem"))}
          />
          <ToolbarButton
            label={isTerminal ? ">" : "Quote"}
            active={() => isFormatActive("blockquote")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleWrap("blockquote"))}
          />
          <ToolbarButton
            label={isTerminal ? "```" : "Code Block"}
            active={() => isFormatActive("codeBlock")}
            disabled={isDisabled}
            onPress={() => runCommand(toggleNode("codeBlock", "paragraph"))}
          />

          {!isTerminal && <Separator orientation="vertical" class="h-4 mx-1" />}

          <Button
            size="sm"
            variant={availableSelection() ? "secondary" : "ghost"}
            disabled={!availableSelection() || isCommentsDisabled()}
            onPress={() => startCommentOnSelection()}
            tooltip={
              availableSelection()
                ? "Add a comment anchored to the selected text"
                : "Select text in the document to add a comment"
            }
            class="px-2.5 h-7 gap-1.5 terminal:px-1 terminal:h-auto"
            testID="doc-toolbar-comment-btn"
          >
            {!isTerminal && (
              <DocIcon name="messageSquarePlus" size={12} class="tint-foreground/80" />
            )}
            <Text class="text-xs font-medium">Comment</Text>
          </Button>
        </View>

        <Text class="text-xs text-muted-foreground" testID="doc-stats">
          {`${stats().words} words · ${stats().chars} chars`}
        </Text>
      </View>

      {/* Error banner */}
      {(opened.error() || live.error() || actionError()) && (
        <View class="px-5 pt-3">
          <Alert variant="destructive">
            <AlertDescription>
              {formatError(opened.error() ?? live.error() ?? actionError())}
            </AlertDescription>
          </Alert>
        </View>
      )}

      {/* Main collaborative document body + optional comments panel */}
      {!opened.error() &&
      !live.error() &&
      (opened.loading() || (objectId() !== null && live.status() === "loading")) ? (
        <View class="flex-1">
          <View class="px-5 pt-4 flex-row items-center gap-2 terminal:px-2 terminal:pt-1">
            <Spinner size="sm" />
            <Text class="text-xs text-muted-foreground">Opening live document...</Text>
          </View>
          <DocumentSkeleton />
        </View>
      ) : !commentsOpen() ? (
        editorPane
      ) : compact() ? (
        commentsNode()
      ) : (
        <ResizablePanelGroup axis="horizontal" class="flex-1 min-h-0">
          <ResizablePanel minSize={isTerminal ? 200 : 360}>{editorPane}</ResizablePanel>
          <ResizablePanel
            preferredSize={isTerminal ? 260 : commentsPanelWidth()}
            minSize={isTerminal ? 192 : 300}
            maxSize={560}
            fixed
            onResize={({ size }) => commentsPanelWidth.set(size)}
          >
            {commentsNode()}
          </ResizablePanel>
        </ResizablePanelGroup>
      )}
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <DocumentApp />
  </CanopyProvider>
));
