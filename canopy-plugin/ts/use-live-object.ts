/**
 * Reactive NSH hook (`useLiveObject`) connecting a plugin frontend to a
 * host-owned Rust CRDT replica via `HostChannel` with an optimistic JS mirror.
 */

import {
  cleanup,
  computed,
  effect,
  host,
  signal,
  type Accessor,
} from "nsh";
import {
  HOST_CHANNELS,
  type LiveDiffBatch,
  type LiveDiffEventPayload,
  type LiveOpenResponse,
  type LivePresenceEventPayload,
  type LiveStateEventPayload,
  type LiveSyncStateWire,
  type LiveUndoRedoResponse,
} from "./generated";
import {
  LiveMirror,
  buildLiveOps,
  type InferLiveSnapshot,
  type LiveSchema,
  type LiveSchemaDef,
  type LiveTx,
} from "./live";

/** Callbacks invoked by `<CanopyProvider>` for events targeting a specific LiveObject handle. */
export interface LiveHandleSubscription {
  onDiff(payload: LiveDiffEventPayload): void;
  onPresence(payload: LivePresenceEventPayload): void;
  onState(payload: LiveStateEventPayload): void;
}

/** Registry function provided by `<CanopyProvider>` to subscribe a live handle ID. */
export type RegisterLiveHandle = (
  handleId: string,
  callbacks: LiveHandleSubscription,
) => () => void;

/** Options for `useLiveObject`. */
export interface UseLiveObjectOptions<P = Record<string, unknown>> {
  /** Minimum interval in milliseconds between outbound presence posts (default: 50ms). */
  presenceThrottleMs?: number;
  /** Optional presence payload published automatically once the handle opens. */
  initialPresence?: P;
}

/** Reactive presence API on an open LiveObject handle. */
export interface LivePresenceHandle<P = Record<string, unknown>> {
  /** Reactive map of remote peer presence states keyed by peer ID. */
  readonly peers: Accessor<Record<string, P>>;
  /** Publishes the local peer's ephemeral presence state, or clears it with `null`. */
  set(state: P | null): void;
}

/** Reactive handle returned by `useLiveObject`. */
export interface LiveObjectHandle<
  S extends LiveSchemaDef,
  P = Record<string, unknown>,
> {
  /** Current sync lifecycle state (`"loading"`, `"synced"`, `"offline"`, `"error"`, or `"closed"`). */
  readonly status: Accessor<LiveSyncStateWire>;
  /** Whether the current user has write access to this LiveObject. */
  readonly writable: Accessor<boolean>;
  /** Whether local optimistic mutations are awaiting server acknowledgement. */
  readonly hasPendingWrites: Accessor<boolean>;
  /** Monotonic revision counter incremented whenever the mirror snapshot changes. */
  readonly version: Accessor<number>;
  /** Whether local CRDT undo is currently available. */
  readonly canUndo: Accessor<boolean>;
  /** Whether local CRDT redo is currently available. */
  readonly canRedo: Accessor<boolean>;
  /** Most recent sync or mutation error message, or `null`. */
  readonly error: Accessor<string | null>;
  /** Reactively reads the current materialized optimistic snapshot. */
  snapshot(): InferLiveSnapshot<S>;
  /** Returns a memoized reactive slice derived from the document snapshot. */
  useSelector<R>(
    selector: (snap: InferLiveSnapshot<S>) => R,
    equals?: (a: R, b: R) => boolean,
  ): Accessor<R>;
  /** Applies typed CRDT mutations optimistically and dispatches them to the host replica. */
  transact(fn: (tx: LiveTx<S>) => void, options?: { undoGroup?: string }): void;
  /** Executes a host-managed local CRDT undo step and reports whether an entry was undone. */
  undo(): Promise<boolean>;
  /** Executes a host-managed local CRDT redo step and reports whether an entry was redone. */
  redo(): Promise<boolean>;
  /** Subscribes to raw CRDT diff batches emitted by the host, returning an unsubscribe function. */
  onDiff(handler: (batch: LiveDiffBatch) => void): () => void;
  /** Ephemeral presence channel scoped to this LiveObject. */
  readonly presence: LivePresenceHandle<P>;
}

const DEFAULT_PRESENCE_THROTTLE_MS = 50;

let nextLocalHandleCounter = 0;

function generateHandleId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }

  nextLocalHandleCounter += 1;

  return `live-handle-${Date.now()}-${nextLocalHandleCounter}`;
}

type BufferedLiveEvent =
  | { kind: "diff"; payload: LiveDiffEventPayload }
  | { kind: "presence"; payload: LivePresenceEventPayload }
  | { kind: "state"; payload: LiveStateEventPayload };

/** Creates a reactive LiveObject handle bound to `registerHandle`. */
export function createLiveObjectHook<
  S extends LiveSchemaDef,
  P = Record<string, unknown>,
>(
  registerHandle: RegisterLiveHandle,
  schema: LiveSchema<S>,
  objectIdOrAccessor: Accessor<string | null | undefined> | string | null | undefined,
  options?: UseLiveObjectOptions<P>,
): LiveObjectHandle<S, P> {
  const mirror = new LiveMirror(schema);
  const status = signal<LiveSyncStateWire>("loading");
  const writable = signal(false);
  const hasPendingWrites = signal(false);
  const version = signal(0);
  const canUndo = signal(false);
  const canRedo = signal(false);
  const error = signal<string | null>(null);
  const peers = signal<Record<string, P>>({});

  const diffListeners = new Set<(batch: LiveDiffBatch) => void>();
  const throttleMs = Math.max(0, options?.presenceThrottleMs ?? DEFAULT_PRESENCE_THROTTLE_MS);

  let activeHandleId: string | null = null;
  let nextTxId = 0;
  let lastPresenceSentAt = 0;
  let pendingPresence: P | null | undefined = undefined;
  let presenceTimer: ReturnType<typeof setTimeout> | null = null;

  const clearPresenceTimer = () => {
    if (presenceTimer !== null) {
      clearTimeout(presenceTimer);
      presenceTimer = null;
    }
  };

  const sendPresenceNow = (handleId: string, state: P | null) => {
    lastPresenceSentAt = Date.now();
    pendingPresence = undefined;

    try {
      host.post(HOST_CHANNELS.livePresence, {
        handleId,
        state: state ?? null,
      });
    } catch {
      // Ignore if host channel is unavailable during teardown.
    }
  };

  const setPresence = (state: P | null) => {
    const handleId = activeHandleId;

    if (!handleId) {
      pendingPresence = state;
      return;
    }

    const elapsed = Date.now() - lastPresenceSentAt;

    if (throttleMs === 0 || elapsed >= throttleMs) {
      clearPresenceTimer();
      sendPresenceNow(handleId, state);
      return;
    }

    pendingPresence = state;

    if (presenceTimer === null) {
      presenceTimer = setTimeout(() => {
        presenceTimer = null;

        if (activeHandleId && pendingPresence !== undefined) {
          sendPresenceNow(activeHandleId, pendingPresence);
        }
      }, throttleMs - elapsed);
    }
  };

  effect(() => {
    const objectId =
      typeof objectIdOrAccessor === "function" ? objectIdOrAccessor() : objectIdOrAccessor;

    activeHandleId = null;
    pendingPresence = undefined;
    lastPresenceSentAt = 0;
    clearPresenceTimer();
    mirror.reset({});
    status.set("loading");
    writable.set(false);
    hasPendingWrites.set(false);
    canUndo.set(false);
    canRedo.set(false);
    error.set(null);
    peers.set({});
    version.update((v) => v + 1);

    if (!objectId) {
      return;
    }

    let cancelled = false;
    let hydrated = false;
    let openedHandleId: string | null = null;
    const requestedHandleId = generateHandleId();
    const earlyEvents: BufferedLiveEvent[] = [];

    const applyDiff = (payload: LiveDiffEventPayload) => {
      if (payload.resetSnapshot !== undefined) {
        mirror.reset(payload.resetSnapshot);
        canUndo.set(payload.canUndo);
        canRedo.set(payload.canRedo);
        version.update((v) => v + 1);
      } else {
        const touched = mirror.applyDiffBatch(payload.batch, payload.createdTreeNodes);
        canUndo.set(payload.canUndo);
        canRedo.set(payload.canRedo);

        if (touched.size > 0 || payload.batch.diffs.length > 0) {
          version.update((v) => v + 1);
        }
      }

      for (const listener of diffListeners) {
        listener(payload.batch);
      }
    };

    const applyPresence = (payload: LivePresenceEventPayload) => {
      peers.set((payload.peers ?? {}) as Record<string, P>);
    };

    const applyState = (payload: LiveStateEventPayload) => {
      status.set(payload.state);
      writable.set(payload.writable);
      hasPendingWrites.set(payload.pendingWrites);
      canUndo.set(payload.canUndo);
      canRedo.set(payload.canRedo);
      error.set(payload.error ?? null);
    };

    // Register before calling liveOpen so early events arriving right after open are buffered and replayed.
    let unregisterEvents: (() => void) | null = registerHandle(requestedHandleId, {
      onDiff(payload) {
        if (cancelled) {
          return;
        }

        if (!hydrated) {
          earlyEvents.push({ kind: "diff", payload });
          return;
        }

        applyDiff(payload);
      },
      onPresence(payload) {
        if (cancelled) {
          return;
        }

        if (!hydrated) {
          earlyEvents.push({ kind: "presence", payload });
          return;
        }

        applyPresence(payload);
      },
      onState(payload) {
        if (cancelled) {
          return;
        }

        if (!hydrated) {
          earlyEvents.push({ kind: "state", payload });
          return;
        }

        applyState(payload);
      },
    });

    cleanup(() => {
      cancelled = true;
      clearPresenceTimer();

      if (unregisterEvents) {
        unregisterEvents();
        unregisterEvents = null;
      }

      if (openedHandleId) {
        const closingId = openedHandleId;
        openedHandleId = null;

        if (activeHandleId === closingId) {
          activeHandleId = null;
        }

        try {
          host.post(HOST_CHANNELS.liveClose, { handleId: closingId });
        } catch {
          // Ignore teardown errors when host is closing.
        }
      }
    });

    void host
      .call(HOST_CHANNELS.liveOpen, { objectId, handleId: requestedHandleId })
      .then((raw) => {
        const response = raw as LiveOpenResponse;

        if (cancelled) {
          try {
            host.post(HOST_CHANNELS.liveClose, { handleId: response.handleId });
          } catch {
            // Ignore teardown errors.
          }

          return;
        }

        openedHandleId = response.handleId;
        activeHandleId = response.handleId;

        if (response.handleId !== requestedHandleId) {
          if (unregisterEvents) {
            unregisterEvents();
          }

          unregisterEvents = registerHandle(response.handleId, {
            onDiff(payload) {
              if (!cancelled) {
                applyDiff(payload);
              }
            },
            onPresence(payload) {
              if (!cancelled) {
                applyPresence(payload);
              }
            },
            onState(payload) {
              if (!cancelled) {
                applyState(payload);
              }
            },
          });
        }

        mirror.reset(response.snapshot);
        status.set(response.syncState);
        writable.set(response.writable);
        hasPendingWrites.set(Boolean(response.pendingWrites));
        canUndo.set(response.canUndo);
        canRedo.set(response.canRedo);
        error.set(null);
        peers.set((response.presence ?? {}) as Record<string, P>);
        hydrated = true;
        version.update((v) => v + 1);

        for (const buffered of earlyEvents.splice(0)) {
          if (buffered.kind === "diff") {
            applyDiff(buffered.payload);
          } else if (buffered.kind === "presence") {
            applyPresence(buffered.payload);
          } else {
            applyState(buffered.payload);
          }
        }

        if (pendingPresence !== undefined) {
          sendPresenceNow(response.handleId, pendingPresence);
        } else if (options?.initialPresence !== undefined) {
          sendPresenceNow(response.handleId, options.initialPresence);
        }
      })
      .catch((err: unknown) => {
        if (cancelled) {
          return;
        }

        if (unregisterEvents) {
          unregisterEvents();
          unregisterEvents = null;
        }

        status.set("error");
        error.set(err instanceof Error ? err.message : String(err));
      });
  });

  cleanup(() => {
    clearPresenceTimer();
    diffListeners.clear();
  });

  const snapshot = (): InferLiveSnapshot<S> => {
    version();
    return mirror.snapshot();
  };

  const useSelector = <R>(
    selector: (snap: InferLiveSnapshot<S>) => R,
    equals?: (a: R, b: R) => boolean,
  ): Accessor<R> => {
    return computed(
      () => {
        version();
        return selector(mirror.snapshot());
      },
      equals ? { equals } : undefined,
    );
  };

  const transact = (fn: (tx: LiveTx<S>) => void, txOptions?: { undoGroup?: string }): void => {
    const handleId = activeHandleId;

    if (!handleId || !writable()) {
      return;
    }

    const ops = buildLiveOps(schema, fn, mirror.snapshot());

    if (ops.length === 0) {
      return;
    }

    const touched = mirror.applyOps(ops);

    if (touched.size > 0) {
      version.update((v) => v + 1);
    }

    nextTxId += 1;

    host.post(HOST_CHANNELS.liveMutate, {
      handleId,
      txId: nextTxId,
      ops,
      ...(txOptions?.undoGroup ? { undoGroup: txOptions.undoGroup } : {}),
    });
  };

  const undo = async (): Promise<boolean> => {
    const handleId = activeHandleId;

    if (!handleId || !writable()) {
      return false;
    }

    const res = (await host.call(HOST_CHANNELS.liveUndo, { handleId })) as LiveUndoRedoResponse;
    canUndo.set(res.canUndo);
    canRedo.set(res.canRedo);

    return res.applied;
  };

  const redo = async (): Promise<boolean> => {
    const handleId = activeHandleId;

    if (!handleId || !writable()) {
      return false;
    }

    const res = (await host.call(HOST_CHANNELS.liveRedo, { handleId })) as LiveUndoRedoResponse;
    canUndo.set(res.canUndo);
    canRedo.set(res.canRedo);

    return res.applied;
  };

  const onDiff = (handler: (batch: LiveDiffBatch) => void): (() => void) => {
    diffListeners.add(handler);

    const unsubscribe = () => {
      diffListeners.delete(handler);
    };

    cleanup(unsubscribe);

    return unsubscribe;
  };

  return {
    status,
    writable,
    hasPendingWrites,
    version,
    canUndo,
    canRedo,
    error,
    snapshot,
    useSelector,
    transact,
    undo,
    redo,
    onDiff,
    presence: {
      peers,
      set: setPresence,
    },
  };
}
