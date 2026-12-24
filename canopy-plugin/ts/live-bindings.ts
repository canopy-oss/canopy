/**
 * Reusable NSH editor and canvas bindings for Canopy LiveObjects.
 *
 * Bridges native NSH `<RichEditor>`, `<Editor>`, and `<Canvas>` surfaces to
 * CRDT containers and ephemeral collaborator presence.
 */

import { cleanup, computed, effect, signal, type Accessor } from "nsh";
import {
  setTextSelection,
  type EditorDecoration,
  type EditorPosition,
  type RichDecoration,
  type RichEditorSession,
} from "nsh/base";
import type { LiveSchemaDef, LiveTextTx, LiveTx } from "./live";
import type { LiveObjectHandle } from "./use-live-object";

/** Ephemeral presence payload published by `bindRichEditor`. */
export interface RichEditorPeerPresence {
  userId?: string;
  name?: string;
  color?: string;
  anchor?: number;
  head?: number;
  focused?: boolean;
  [key: string]: unknown;
}

/** Positioned remote collaborator caret for rendering inside `<RichEditor contentLayer={...} />`. */
export interface RemoteRichCaret {
  readonly peerKey: string;
  readonly userId?: string;
  readonly name: string;
  readonly color: string;
  readonly x: number;
  readonly y: number;
  readonly height: number;
}

/** Options for `bindRichEditor`. */
export interface BindRichEditorOptions<
  S extends LiveSchemaDef,
  P extends RichEditorPeerPresence = RichEditorPeerPresence,
> {
  /** Open LiveObject handle backing this editor. */
  live: LiveObjectHandle<S, P>;
  /** Selector returning the current Markdown string from the LiveObject snapshot. */
  getText: (snap: ReturnType<LiveObjectHandle<S, P>["snapshot"]>) => string;
  /** Selector returning the target `LiveTextTx` inside a transaction. */
  textTx: (tx: LiveTx<S>) => LiveTextTx;
  /** Optional key of a `RichEditorPlugin` to receive remote selection highlights. */
  presencePluginKey?: string;
  /** Optional accessor returning local user identity metadata attached to presence updates. */
  localPeer?: Accessor<{ userId?: string; name?: string; color?: string } | null>;
  /** Peer key prefix or userId to exclude from remote carets (defaults to matching `localPeer().userId`). */
  isLocalPeer?: (peerKey: string, peer: P) => boolean;
}

/** Reactive handle returned by `bindRichEditor`. */
export interface RichEditorBinding {
  /** Positioned remote collaborator carets in `<RichEditor>` content-layer coordinates. */
  readonly remoteCarets: Accessor<RemoteRichCaret[]>;
  /** Current document revision counter for reacting to formatting/selection state changes. */
  readonly editorRevision: Accessor<number>;
  /** Recomputes remote caret coordinates (call from `onScroll` or `onContentSizeChange`). */
  refreshCarets(): void;
  /** Disconnects all editor listeners. */
  dispose(): void;
}

const PEER_COLORS = [
  "#2563eb",
  "#dc2626",
  "#059669",
  "#d97706",
  "#7c3aed",
  "#db2777",
  "#0891b2",
  "#65a30d",
];

const PEER_SELECTION_CLASSES = [
  "bg-blue-500/25",
  "bg-red-500/25",
  "bg-emerald-500/25",
  "bg-amber-500/25",
  "bg-violet-500/25",
  "bg-pink-500/25",
  "bg-cyan-500/25",
  "bg-lime-500/25",
];

function peerColorIndex(id: string): number {
  let hash = 0;

  for (let i = 0; i < id.length; i++) {
    hash = (hash * 31 + id.charCodeAt(i)) | 0;
  }

  return Math.abs(hash) % PEER_COLORS.length;
}

/** Deterministically picks a high-contrast collaborator color for a user or peer ID. */
export function peerColorForId(id: string): string {
  return PEER_COLORS[peerColorIndex(id)];
}

function readCaretRect(
  editor: RichEditorSession,
  pos: number,
): { x: number; y: number; height: number } | null {
  try {
    const raw = editor.coordsAtPos(pos) as
      | { x?: number; y?: number; height?: number }
      | null
      | undefined;

    if (raw && typeof raw.x === "number" && typeof raw.y === "number") {
      return {
        x: raw.x,
        y: raw.y,
        height: typeof raw.height === "number" && raw.height > 0 ? raw.height : 20,
      };
    }
  } catch {
    // Position may momentarily exceed document length before remote edits converge.
  }

  return null;
}

/**
 * Binds an NSH `RichEditorSession` bidirectionally to a LiveObject `LiveText` container
 * storing Markdown, plus ephemeral remote carets and selection highlights.
 */
export function bindRichEditor<
  S extends LiveSchemaDef,
  P extends RichEditorPeerPresence = RichEditorPeerPresence,
>(
  editor: RichEditorSession,
  options: BindRichEditorOptions<S, P>,
): RichEditorBinding {
  const { live, getText, textTx, presencePluginKey, localPeer, isLocalPeer } = options;
  const editorRevision = signal(editor.revision);
  const caretRefreshTick = signal(0);

  let lastIncomingMarkdown = "";
  let lastSerializedMarkdown = "";
  let lastProcessedRevision = editor.revision;
  let hydrated = false;

  const publishPresence = (focused: boolean) => {
    const sel = editor.selection;
    const local = localPeer ? localPeer() : null;
    const userId = local?.userId;

    live.presence.set({
      ...(userId ? { userId } : {}),
      ...(local?.name ? { name: local.name } : {}),
      color: local?.color ?? (userId ? peerColorForId(userId) : PEER_COLORS[0]),
      anchor: typeof sel?.anchor === "number" ? sel.anchor : 1,
      head: typeof sel?.head === "number" ? sel.head : 1,
      focused,
    } as P);
  };

  const applyRemoteMarkdown = (nextMarkdown: string) => {
    // Flush any uncommitted local keystrokes before applying remote content so CRDT merges both.
    if (hydrated && editor.revision > lastProcessedRevision) {
      const pendingLocal = editor.getMarkdown();

      if (pendingLocal !== lastSerializedMarkdown) {
        lastSerializedMarkdown = pendingLocal;
        lastIncomingMarkdown = pendingLocal;
        lastProcessedRevision = editor.revision;

        live.transact((tx) => {
          textTx(tx).update(pendingLocal);
        });
      }
    }

    const prevSel = editor.selection;
    const wasFocused = editor.isFocused;

    editor.setContent(nextMarkdown, "markdown");
    lastIncomingMarkdown = nextMarkdown;
    lastSerializedMarkdown = editor.getMarkdown();
    lastProcessedRevision = editor.revision;

    if (
      wasFocused &&
      typeof prevSel?.anchor === "number" &&
      typeof prevSel?.head === "number"
    ) {
      try {
        editor.run(setTextSelection(prevSel.anchor, prevSel.head));
        lastProcessedRevision = editor.revision;
      } catch {
        // Ignore out-of-range restored cursor when remote edit shortened the document.
      }
    }

    editorRevision.set(editor.revision);
    caretRefreshTick.update((n) => n + 1);
  };

  const textAccessor = live.useSelector(getText);

  effect(() => {
    editor.setEditable(live.writable());
  });

  effect(() => {
    const status = live.status();
    const incoming = textAccessor();

    if (status === "loading") {
      hydrated = false;
      return;
    }

    if (!hydrated || incoming !== lastIncomingMarkdown) {
      hydrated = true;
      applyRemoteMarkdown(incoming);
    }
  });

  const unsubUpdate = editor.on("update", () => {
    editorRevision.set(editor.revision);

    if (!hydrated) {
      return;
    }

    const currentMarkdown = editor.getMarkdown();
    lastProcessedRevision = editor.revision;

    if (currentMarkdown === lastSerializedMarkdown) {
      return;
    }

    lastSerializedMarkdown = currentMarkdown;
    lastIncomingMarkdown = currentMarkdown;

    live.transact((tx) => {
      textTx(tx).update(currentMarkdown);
    });

    publishPresence(editor.isFocused);
    caretRefreshTick.update((n) => n + 1);
  });

  const unsubSelection = editor.on("selectionUpdate", () => {
    editorRevision.set(editor.revision);
    publishPresence(editor.isFocused);
  });

  const unsubFocus = editor.on("focus", () => {
    publishPresence(true);
  });

  const unsubBlur = editor.on("blur", () => {
    publishPresence(false);
  });

  const remoteCarets = computed<RemoteRichCaret[]>(() => {
    caretRefreshTick();
    editorRevision();

    const peersMap = live.presence.peers();
    const local = localPeer ? localPeer() : null;
    const carets: RemoteRichCaret[] = [];
    const decorations: RichDecoration[] = [];

    for (const [peerKey, rawPeer] of Object.entries(peersMap)) {
      if (!rawPeer || typeof rawPeer !== "object") {
        continue;
      }

      if (isLocalPeer) {
        if (isLocalPeer(peerKey, rawPeer)) {
          continue;
        }
      } else if (local?.userId && rawPeer.userId === local.userId) {
        continue;
      }

      const color =
        typeof rawPeer.color === "string" && rawPeer.color.length > 0
          ? rawPeer.color
          : peerColorForId(rawPeer.userId ?? peerKey);
      const name =
        typeof rawPeer.name === "string" && rawPeer.name.length > 0
          ? rawPeer.name
          : "Collaborator";
      const anchor = typeof rawPeer.anchor === "number" ? rawPeer.anchor : null;
      const head = typeof rawPeer.head === "number" ? rawPeer.head : null;

      if (head !== null) {
        const rect = readCaretRect(editor, head);

        if (rect) {
          carets.push({
            peerKey,
            userId: rawPeer.userId,
            name,
            color,
            x: rect.x,
            y: rect.y,
            height: rect.height,
          });
        }
      }

      if (presencePluginKey && anchor !== null && head !== null && anchor !== head) {
        const from = Math.min(anchor, head);
        const to = Math.max(anchor, head);
        const selectionClass = PEER_SELECTION_CLASSES[peerColorIndex(rawPeer.userId ?? peerKey)];

        decorations.push({
          kind: "inline",
          from,
          to,
          attrs: {
            class: selectionClass,
          },
        });
      }
    }

    if (presencePluginKey) {
      try {
        editor.setDecorations(presencePluginKey, decorations);
      } catch {
        // Ignore if plugin key is not registered or range is transiently invalid.
      }
    }

    return carets;
  });

  const dispose = () => {
    unsubUpdate();
    unsubSelection();
    unsubFocus();
    unsubBlur();
  };

  cleanup(dispose);

  return {
    remoteCarets,
    editorRevision,
    refreshCarets: () => caretRefreshTick.update((n) => n + 1),
    dispose,
  };
}

/** Ephemeral presence payload for a collaborative code `<Editor>`. */
export interface CodeEditorPeerPresence {
  userId?: string;
  name?: string;
  color?: string;
  start?: EditorPosition;
  end?: EditorPosition;
}

/** Options for `bindCodeEditor`. */
export interface BindCodeEditorOptions<
  S extends LiveSchemaDef,
  P extends CodeEditorPeerPresence = CodeEditorPeerPresence,
> {
  live: LiveObjectHandle<S, P>;
  getText: (snap: ReturnType<LiveObjectHandle<S, P>["snapshot"]>) => string;
  textTx: (tx: LiveTx<S>) => LiveTextTx;
  localUserId?: Accessor<string | null | undefined>;
}

/** Reactive value, change handler, and remote selection decorations for an NSH `<Editor>`. */
export interface CodeEditorBinding {
  readonly value: Accessor<string>;
  readonly decorations: Accessor<EditorDecoration[]>;
  onChange(nextText: string): void;
  onSelectionChange(start: EditorPosition, end: EditorPosition, name?: string): void;
}

/** Binds an NSH `<Editor>` to a LiveObject `LiveText` container and peer selection decorations. */
export function bindCodeEditor<
  S extends LiveSchemaDef,
  P extends CodeEditorPeerPresence = CodeEditorPeerPresence,
>(options: BindCodeEditorOptions<S, P>): CodeEditorBinding {
  const { live, getText, textTx, localUserId } = options;
  const value = live.useSelector(getText);

  const decorations = computed<EditorDecoration[]>(() => {
    const peersMap = live.presence.peers();
    const selfId = localUserId ? localUserId() : null;
    const out: EditorDecoration[] = [];

    for (const [peerKey, peer] of Object.entries(peersMap)) {
      if (!peer || typeof peer !== "object" || !peer.start || !peer.end) {
        continue;
      }

      if (selfId && peer.userId === selfId) {
        continue;
      }

      const color = peer.color ?? peerColorForId(peer.userId ?? peerKey);

      out.push({
        range: { start: peer.start, end: peer.end },
        style: { backgroundColor: `${color}33` },
      });
    }

    return out;
  });

  return {
    value,
    decorations,
    onChange(nextText: string) {
      if (nextText === value()) {
        return;
      }

      live.transact((tx) => {
        textTx(tx).update(nextText);
      });
    },
    onSelectionChange(start: EditorPosition, end: EditorPosition, name?: string) {
      const userId = localUserId ? localUserId() ?? undefined : undefined;

      live.presence.set({
        ...(userId ? { userId } : {}),
        ...(name ? { name } : {}),
        color: userId ? peerColorForId(userId) : PEER_COLORS[0],
        start,
        end,
      } as P);
    },
  };
}

/** Camera transform for infinite 2D collaborative `<Canvas>` surfaces. */
export interface LiveCanvasViewport {
  x: number;
  y: number;
  zoom: number;
}

/** Converts screen-space pointer coordinates to world-space canvas coordinates. */
export function screenToWorld(
  viewport: LiveCanvasViewport,
  screenX: number,
  screenY: number,
): { x: number; y: number } {
  const zoom = viewport.zoom > 0 ? viewport.zoom : 1;

  return {
    x: (screenX - viewport.x) / zoom,
    y: (screenY - viewport.y) / zoom,
  };
}

/** Converts world-space canvas coordinates to screen-space coordinates. */
export function worldToScreen(
  viewport: LiveCanvasViewport,
  worldX: number,
  worldY: number,
): { x: number; y: number } {
  return {
    x: worldX * viewport.zoom + viewport.x,
    y: worldY * viewport.zoom + viewport.y,
  };
}

/**
 * Throttles high-frequency drag transactions into a single `undoGroup` so an entire
 * drag gesture collapses into one undo step while keeping frame updates smooth.
 */
export function createThrottledTransact<S extends LiveSchemaDef>(
  live: LiveObjectHandle<S, any>,
  intervalMs = 16,
): {
  schedule(undoGroup: string, fn: (tx: LiveTx<S>) => void): void;
  flush(): void;
} {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let lastRunAt = 0;
  let pending: { undoGroup: string; fn: (tx: LiveTx<S>) => void } | null = null;

  const run = (undoGroup: string, fn: (tx: LiveTx<S>) => void) => {
    lastRunAt = Date.now();
    live.transact(fn, { undoGroup });
  };

  const flush = () => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }

    if (pending) {
      const next = pending;
      pending = null;
      run(next.undoGroup, next.fn);
    }
  };

  cleanup(() => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }

    pending = null;
  });

  return {
    schedule(undoGroup: string, fn: (tx: LiveTx<S>) => void) {
      const elapsed = Date.now() - lastRunAt;

      if (elapsed >= intervalMs) {
        if (timer !== null) {
          clearTimeout(timer);
          timer = null;
        }

        pending = null;
        run(undoGroup, fn);
        return;
      }

      pending = { undoGroup, fn };

      if (timer === null) {
        timer = setTimeout(flush, intervalMs - elapsed);
      }
    },
    flush,
  };
}
