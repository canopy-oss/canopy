import {
  cleanup,
  context,
  effect,
  host,
  setColorScheme,
  setTheme,
  signal,
  type Accessor,
  type JSX,
} from "nsh";
import {
  HOST_CHANNELS,
  type CanopyHostParams,
  type CanopyTheme,
  type GetUsersResponse,
  type HostLinkStatePayload,
  type HostLinkStateWire,
  type LiveDiffEventPayload,
  type LivePresenceEventPayload,
  type LiveStateEventPayload,
  type PluginEventPayload,
  type UserPageWire,
  type UserProfileWire,
  type UserQueryRequest,
} from "./generated";
import type { LiveSchema, LiveSchemaDef } from "./live";
import {
  createLiveObjectHook,
  type LiveHandleSubscription,
  type LiveObjectHandle,
  type RegisterLiveHandle,
  type UseLiveObjectOptions,
} from "./use-live-object";

/** Maps every public method on a `CanopyPlugin` subclass to an async RPC call. */
export type ServiceClient<S> = {
  [K in keyof S as S[K] extends (...args: any[]) => any ? K : never]: S[K] extends (
    ...args: infer Args
  ) => infer Ret
    ? (...args: Args) => Promise<Awaited<Ret>>
    : never;
};

/** Extracts the event map declared on a `CanopyPlugin` subclass. */
export type ServiceEvents<S> = S extends { readonly __events?: infer E }
  ? NonNullable<E>
  : Record<string, unknown>;

/** Discriminated union of all events declared on a `CanopyPlugin` subclass. */
export type ServiceEvent<S> = {
  [K in keyof ServiceEvents<S> & string]: { name: K; payload: ServiceEvents<S>[K] };
}[keyof ServiceEvents<S> & string];

/** Partial map of per-event handlers inferred from a `CanopyPlugin` subclass. */
export type ServiceEventHandlers<S> = {
  [K in keyof ServiceEvents<S> & string]?: (payload: ServiceEvents<S>[K]) => void;
};

/** Summary of the active tenant passed by the Canopy host. */
export interface TenantSummary {
  /** URL-safe tenant slug identifier. */
  readonly slug: string;
  /** Human-readable tenant display name. */
  readonly name: string;
}

/** Typed Canopy host interface returned by `useCanopy<S>()`. */
export interface CanopyHook<S> {
  /** Typed RPC proxy invoking `@rpc` methods on the plugin's backend service `S`. */
  readonly rpc: ServiceClient<S>;
  /** Reactive connection status of the host WebSocket link. */
  readonly linkState: Accessor<HostLinkStateWire>;
  /** Reactive Canopy theme tokens and appearance mode synced from the host. */
  readonly theme: Accessor<CanopyTheme | null>;
  /** Reactive profile of the authenticated user. */
  readonly currentUser: Accessor<UserProfileWire | null>;
  /** Reactive summary of the current tenant. */
  readonly tenant: Accessor<TenantSummary | null>;
  /** Subscribes to plugin events using a handler map or discriminated-union callback, returning an unsubscribe function. */
  onEvent(handler: ((event: ServiceEvent<S>) => void) | ServiceEventHandlers<S>): () => void;
  /** Fetches user profiles by ID and returns them keyed by user ID. */
  getUsers(ids: readonly string[]): Promise<Record<string, UserProfileWire>>;
  /** Queries the tenant user directory with optional search, kind filter, and cursor pagination. */
  listUsers(query?: UserQueryRequest): Promise<UserPageWire>;
  /** Reactively resolves and caches a single user profile by ID. */
  useUser(
    id: Accessor<string | null | undefined> | string | null | undefined,
  ): Accessor<UserProfileWire | null>;
  /** Reactively resolves and caches a batch of user profiles keyed by ID. */
  useUsers(
    ids: Accessor<readonly string[]> | readonly string[],
  ): Accessor<Record<string, UserProfileWire>>;
  /** Opens a reactive LiveObject CRDT handle backed by the host replica. */
  useLiveObject<S extends LiveSchemaDef, P = Record<string, unknown>>(
    schema: LiveSchema<S>,
    objectId: Accessor<string | null | undefined> | string | null | undefined,
    options?: UseLiveObjectOptions<P>,
  ): LiveObjectHandle<S, P>;
  /** Requests the host shell to show or hide the outer profile navigation rail. */
  setRailHidden(hidden: boolean): Promise<void>;
}

interface CanopyContextValue {
  readonly linkState: Accessor<HostLinkStateWire>;
  readonly theme: Accessor<CanopyTheme | null>;
  readonly currentUser: Accessor<UserProfileWire | null>;
  readonly tenant: Accessor<TenantSummary | null>;
  call(fn: string, args: unknown[]): Promise<unknown>;
  subscribe(handler: (event: PluginEventPayload) => void): () => void;
  registerLiveHandle: RegisterLiveHandle;
  getUsers(ids: readonly string[]): Promise<Record<string, UserProfileWire>>;
  listUsers(query?: UserQueryRequest): Promise<UserPageWire>;
  setRailHidden(hidden: boolean): Promise<void>;
}

const CanopyContext = context<CanopyContextValue | null>(null);

function applyHostTheme(theme: unknown): void {
  if (!theme || typeof theme !== "object") {
    return;
  }

  const candidate = theme as Partial<CanopyTheme>;

  if (!candidate.cssVars) {
    return;
  }

  setTheme(candidate as CanopyTheme);

  if (
    candidate.appearance === "light" ||
    candidate.appearance === "dark" ||
    candidate.appearance === "system"
  ) {
    setColorScheme(candidate.appearance);
  }
}

function initialLinkState(params: CanopyHostParams): HostLinkStateWire {
  return params.linkState === "connected" ? "connected" : "disconnected";
}

function createRpcProxy<S>(call: (fn: string, args: unknown[]) => Promise<unknown>): ServiceClient<S> {
  return new Proxy(
    {},
    {
      get(_target, prop) {
        if (typeof prop !== "string" || prop === "then") {
          return undefined;
        }

        return (...args: unknown[]) => call(prop, args);
      },
    },
  ) as ServiceClient<S>;
}

/** Props accepted by `<CanopyProvider>`. */
export interface CanopyProviderProps {
  /** Descendant elements mounted inside the Canopy host context. */
  children?: JSX.Element;
}

/** Provides Canopy host RPC, link state, theme synchronization, user directory, and live events to child components. */
export function CanopyProvider(props: CanopyProviderProps): JSX.Element {
  const params = (host.params ?? {}) as CanopyHostParams;
  const linkState = signal<HostLinkStateWire>(initialLinkState(params));
  const theme = signal<CanopyTheme | null>(params.theme ?? null);
  const currentUser = signal<UserProfileWire | null>(params.currentUser ?? null);
  const rawTenant = (params as { tenant?: unknown }).tenant;
  const tenant = signal<TenantSummary | null>(
    rawTenant &&
      typeof rawTenant === "object" &&
      typeof (rawTenant as { slug?: unknown }).slug === "string" &&
      typeof (rawTenant as { name?: unknown }).name === "string"
      ? {
          slug: (rawTenant as { slug: string }).slug,
          name: (rawTenant as { name: string }).name,
        }
      : null,
  );
  const listeners = new Set<(event: PluginEventPayload) => void>();
  const liveHandles = new Map<string, LiveHandleSubscription>();

  const getUsers = async (ids: readonly string[]): Promise<Record<string, UserProfileWire>> => {
    const unique = Array.from(new Set(ids.filter((id) => id.length > 0)));

    if (unique.length === 0) {
      return {};
    }

    const response = (await host.call(HOST_CHANNELS.getUsers, {
      ids: unique,
    })) as GetUsersResponse;

    const map: Record<string, UserProfileWire> = {};

    if (response?.users) {
      for (const user of response.users) {
        map[user.id] = user;
      }
    }

    return map;
  };

  const listUsers = async (query?: UserQueryRequest): Promise<UserPageWire> => {
    return (await host.call(HOST_CHANNELS.listUsers, query ?? {})) as UserPageWire;
  };

  const setRailHidden = async (hidden: boolean): Promise<void> => {
    try {
      await host.call(HOST_CHANNELS.setRailHidden, { hidden });
    } catch {
      // Ignore on hosts that do not expose shell chrome controls.
    }
  };

  if (params.theme) {
    applyHostTheme(params.theme);
  }

  const unsubTheme = host.on(HOST_CHANNELS.theme, (incoming: unknown) => {
    if (incoming && typeof incoming === "object") {
      theme.set(incoming as CanopyTheme);
      applyHostTheme(incoming);
    }
  });

  const unsubLink = host.on(HOST_CHANNELS.linkState, (incoming: unknown) => {
    const parsed = incoming as Partial<HostLinkStatePayload> | null | undefined;

    if (parsed?.state === "connected" || parsed?.state === "disconnected") {
      linkState.set(parsed.state);
    }
  });

  const unsubEvents = host.on(HOST_CHANNELS.event, (incoming: unknown) => {
    const event = (incoming ?? { name: "", payload: null }) as PluginEventPayload;

    for (const listener of listeners) {
      listener(event);
    }
  });

  const unsubLiveDiff = host.on(HOST_CHANNELS.liveDiff, (incoming: unknown) => {
    if (!incoming || typeof incoming !== "object") {
      return;
    }

    const payload = incoming as LiveDiffEventPayload;
    liveHandles.get(payload.handleId)?.onDiff(payload);
  });

  const unsubLivePresence = host.on(HOST_CHANNELS.livePresenceEvent, (incoming: unknown) => {
    if (!incoming || typeof incoming !== "object") {
      return;
    }

    const payload = incoming as LivePresenceEventPayload;
    liveHandles.get(payload.handleId)?.onPresence(payload);
  });

  const unsubLiveState = host.on(HOST_CHANNELS.liveState, (incoming: unknown) => {
    if (!incoming || typeof incoming !== "object") {
      return;
    }

    const payload = incoming as LiveStateEventPayload;
    liveHandles.get(payload.handleId)?.onState(payload);
  });

  cleanup(() => {
    unsubTheme();
    unsubLink();
    unsubEvents();
    unsubLiveDiff();
    unsubLivePresence();
    unsubLiveState();
    listeners.clear();
    liveHandles.clear();
  });

  const registerLiveHandle: RegisterLiveHandle = (handleId, callbacks) => {
    liveHandles.set(handleId, callbacks);

    return () => {
      if (liveHandles.get(handleId) === callbacks) {
        liveHandles.delete(handleId);
      }
    };
  };

  const value: CanopyContextValue = {
    linkState,
    theme,
    currentUser,
    tenant,
    call: (fn, args) =>
      host.call(HOST_CHANNELS.rpc, {
        function: fn,
        data: args,
      }),
    subscribe: (handler) => {
      listeners.add(handler);

      return () => {
        listeners.delete(handler);
      };
    },
    registerLiveHandle,
    getUsers,
    listUsers,
    setRailHidden,
  };

  return <CanopyContext.Provider value={value}>{props.children}</CanopyContext.Provider>;
}

/** Returns typed RPC, link state, theme, user directory, and auto-cleaned event helpers from `<CanopyProvider>`. */
export function useCanopy<S = unknown>(): CanopyHook<S> {
  const ctx = CanopyContext();

  if (!ctx) {
    throw new Error("useCanopy() must be called inside <CanopyProvider>");
  }

  const rpc = createRpcProxy<S>(ctx.call);

  const onEvent = (
    handler: ((event: ServiceEvent<S>) => void) | ServiceEventHandlers<S>,
  ): (() => void) => {
    const unsubscribe =
      typeof handler === "function"
        ? ctx.subscribe((event) => handler(event as ServiceEvent<S>))
        : ctx.subscribe((event) => {
            const fn = (handler as Record<string, ((payload: unknown) => void) | undefined>)[
              event.name
            ];

            fn?.(event.payload);
          });

    cleanup(unsubscribe);

    return unsubscribe;
  };

  const useUser = (
    idOrAccessor: Accessor<string | null | undefined> | string | null | undefined,
  ): Accessor<UserProfileWire | null> => {
    const resolved = signal<UserProfileWire | null>(null);

    effect(() => {
      const id = typeof idOrAccessor === "function" ? idOrAccessor() : idOrAccessor;

      if (!id) {
        resolved.set(null);
        return;
      }

      let active = true;

      cleanup(() => {
        active = false;
      });

      void ctx
        .getUsers([id])
        .then((users) => {
          if (active) {
            resolved.set(users[id] ?? null);
          }
        })
        .catch(() => {});
    });

    return resolved;
  };

  const useUsers = (
    idsOrAccessor: Accessor<readonly string[]> | readonly string[],
  ): Accessor<Record<string, UserProfileWire>> => {
    const resolved = signal<Record<string, UserProfileWire>>({});

    effect(() => {
      const ids = typeof idsOrAccessor === "function" ? idsOrAccessor() : idsOrAccessor;

      if (ids.length === 0) {
        resolved.set({});
        return;
      }

      let active = true;

      cleanup(() => {
        active = false;
      });

      void ctx
        .getUsers(ids)
        .then((users) => {
          if (active) {
            resolved.set(users);
          }
        })
        .catch(() => {});
    });

    return resolved;
  };

  const useLiveObject = <S extends LiveSchemaDef, P = Record<string, unknown>>(
    schema: LiveSchema<S>,
    objectId: Accessor<string | null | undefined> | string | null | undefined,
    options?: UseLiveObjectOptions<P>,
  ): LiveObjectHandle<S, P> => {
    return createLiveObjectHook(ctx.registerLiveHandle, schema, objectId, options);
  };

  return {
    rpc,
    linkState: ctx.linkState,
    theme: ctx.theme,
    currentUser: ctx.currentUser,
    tenant: ctx.tenant,
    onEvent,
    getUsers: ctx.getUsers,
    listUsers: ctx.listUsers,
    useUser,
    useUsers,
    useLiveObject,
    setRailHidden: ctx.setRailHidden,
  };
}

/** Opens a reactive LiveObject handle from inside `<CanopyProvider>`. */
export function useLiveObject<S extends LiveSchemaDef, P = Record<string, unknown>>(
  schema: LiveSchema<S>,
  objectId: Accessor<string | null | undefined> | string | null | undefined,
  options?: UseLiveObjectOptions<P>,
): LiveObjectHandle<S, P> {
  const ctx = CanopyContext();

  if (!ctx) {
    throw new Error("useLiveObject() must be called inside <CanopyProvider>");
  }

  return createLiveObjectHook(ctx.registerLiveHandle, schema, objectId, options);
}
