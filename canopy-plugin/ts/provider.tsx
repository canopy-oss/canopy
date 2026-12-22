import { cleanup, context, host, setTheme, signal, type Accessor, type JSX } from "nsh";
import {
  HOST_CHANNELS,
  type CanopyHostParams,
  type CanopyTheme,
  type HostLinkStatePayload,
  type HostLinkStateWire,
  type PluginEventPayload,
} from "./generated";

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

/** Typed Canopy host interface returned by `useCanopy<S>()`. */
export interface CanopyHook<S> {
  readonly rpc: ServiceClient<S>;
  readonly linkState: Accessor<HostLinkStateWire>;
  readonly theme: Accessor<CanopyTheme | null>;
  onEvent(handler: ((event: ServiceEvent<S>) => void) | ServiceEventHandlers<S>): () => void;
}

interface CanopyContextValue {
  readonly linkState: Accessor<HostLinkStateWire>;
  readonly theme: Accessor<CanopyTheme | null>;
  call(fn: string, args: unknown[]): Promise<unknown>;
  subscribe(handler: (event: PluginEventPayload) => void): () => void;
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

export interface CanopyProviderProps {
  children?: JSX.Element;
}

/** Provides Canopy host RPC, link state, theme synchronization, and live events to child components. */
export function CanopyProvider(props: CanopyProviderProps): JSX.Element {
  const params = (host.params ?? {}) as CanopyHostParams;
  const linkState = signal<HostLinkStateWire>(initialLinkState(params));
  const theme = signal<CanopyTheme | null>(params.theme ?? null);
  const listeners = new Set<(event: PluginEventPayload) => void>();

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

  cleanup(() => {
    unsubTheme();
    unsubLink();
    unsubEvents();
    listeners.clear();
  });

  const value: CanopyContextValue = {
    linkState,
    theme,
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
  };

  return <CanopyContext.Provider value={value}>{props.children}</CanopyContext.Provider>;
}

/** Returns typed RPC, link state, theme, and auto-cleaned event subscription helpers from `<CanopyProvider>`. */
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

  return {
    rpc,
    linkState: ctx.linkState,
    theme: ctx.theme,
    onEvent,
  };
}
