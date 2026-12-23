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
  type GetUsersRequest,
  type GetUsersResponse,
  type HostAck,
  type HostLinkStatePayload,
  type HostLinkStateWire as HostLinkState,
  type MountSurfaceRequest,
  type MountSurfaceResponse,
  type PluginEventPayload,
  type UnmountSurfaceRequest,
  type UserCursorWire as UserCursor,
  type UserKindWire as UserKind,
  type UserPageWire as UserPage,
  type UserProfileWire as UserProfile,
  type UserQueryRequest as UserQuery,
  type UserRoleWire as UserRole,
  type UserStatusWire as UserStatus,
} from "./generated";
