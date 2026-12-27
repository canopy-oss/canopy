import { effect, host, nativeComponent, signal, Text, View } from "nsh";
import {
  HOST_CHANNELS,
  PLUGIN_SURFACE_COMPONENT,
  type MountSurfaceRequest,
  type MountSurfaceResponse,
} from "./generated";

const NativePluginSurface = nativeComponent<{ surfaceId: string }, {}>(
  PLUGIN_SURFACE_COMPONENT,
  { props: ["surfaceId"] },
);

/** Props accepted by `<PluginSurface>`. */
export interface PluginSurfaceProps {
  /** Target child plugin instance UUID. */
  instanceId: string;
  /** Installed plugin package name to mount for `instanceId`. */
  name: string;
  /** Optional NSH Tailwind class string applied to the outer container view. */
  class?: string;
  /** Optional inline style object applied to the outer container view. */
  style?: Record<string, unknown>;
}

/** Embeds another Canopy plugin instance anywhere inside an NSH layout tree. */
export function PluginSurface(props: PluginSurfaceProps) {
  const surfaceId = signal<string | null>(null);
  const error = signal<string | null>(null);

  effect(() => {
    const req: MountSurfaceRequest = {
      instanceId: props.instanceId,
      name: props.name,
    };

    let cancelled = false;
    let mountedId: string | null = null;

    surfaceId.set(null);
    error.set(null);

    void (host.call(HOST_CHANNELS.mountSurface, req) as Promise<MountSurfaceResponse>)
      .then((res) => {
        if (cancelled) {
          if (res?.surfaceId) {
            void host.call(HOST_CHANNELS.unmountSurface, { surfaceId: res.surfaceId }).catch(() => {});
          }
          return;
        }

        mountedId = res.surfaceId;
        surfaceId.set(res.surfaceId);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          error.set(err instanceof Error ? err.message : String(err));
        }
      });

    return () => {
      cancelled = true;

      if (mountedId) {
        const id = mountedId;
        mountedId = null;
        void host.call(HOST_CHANNELS.unmountSurface, { surfaceId: id }).catch(() => {});
      }
    };
  });

  return (
    <View class={props.class ?? "flex-1"} style={props.style}>
      {error() !== null && (
        <View class="flex-1 items-center justify-center p-4">
          <Text class="text-xs text-destructive">{error()}</Text>
        </View>
      )}

      {surfaceId() !== null && (
        <NativePluginSurface surfaceId={surfaceId()!} class="flex-1" />
      )}
    </View>
  );
}
