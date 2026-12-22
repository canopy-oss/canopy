/**
 * Canopy NSH frontend SDK: `<CanopyProvider>`, `useCanopy<S>()`, and `<PluginSurface>`.
 */

export {
  CanopyProvider,
  useCanopy,
  type CanopyHook,
  type CanopyProviderProps,
  type ServiceClient,
  type ServiceEvent,
  type ServiceEventHandlers,
  type ServiceEvents,
} from "./provider.tsx";

export { PluginSurface, type PluginSurfaceProps } from "./surface.tsx";

export {
  HOST_CHANNELS,
  PLUGIN_SURFACE_COMPONENT,
  type CanopyHostParams,
  type CanopyTheme,
  type HostAck,
  type HostLinkStatePayload,
  type HostLinkStateWire as HostLinkState,
  type MountSurfaceRequest,
  type MountSurfaceResponse,
  type PluginEventPayload,
  type UnmountSurfaceRequest,
} from "./generated";
