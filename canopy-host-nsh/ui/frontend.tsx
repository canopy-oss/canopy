import { horizontalSizeClass, mount, nativeComponent, platform, signal, View } from "nsh";
import { CanopyProvider, PLUGIN_SURFACE_COMPONENT } from "@canopy/plugin-sdk/client";
import { ConsentScreen } from "./components/ConsentScreen";
import { LoadingScreen } from "./components/LoadingScreen";
import {
  ProfileSignInScreen,
  RegistrationScreen,
  WebLoginScreen,
} from "./components/LoginScreen";
import { ProfileRail } from "./components/ProfileRail";
import { SettingsDialog } from "./components/SettingsDialog";
import { onShellState, shellHost } from "./host";
import { initialState, normalizeShellState, type ShellState } from "./types";

const NativePluginSurface = nativeComponent<{ surfaceId: string }, {}>(
  PLUGIN_SURFACE_COMPONENT,
  { props: ["surfaceId"] },
);

function ShellApp() {
  const state = signal<ShellState>(initialState());
  const busy = signal(false);
  const settingsOpen = signal(false);

  onShellState((next) => {
    state.set(normalizeShellState(next));
    busy.set(false);
  });

  const selectedProfile = () => {
    const selected = state().selectedProfile;
    if (!selected) return null;
    return state().profiles.find((profile) => profile.name === selected) ?? null;
  };

  const runAction = async (action: () => Promise<unknown>) => {
    if (busy()) return;
    busy.set(true);

    try {
      await action();
    } catch (err: unknown) {
      state.set({
        ...state(),
        error: err instanceof Error ? err.message : String(err),
      });
      busy.set(false);
    }
  };

  const renderMainPane = () => {
    const current = state();

    switch (current.mode) {
      case "loading":
        return <LoadingScreen />;

      case "login": {
        const active = selectedProfile();

        if (active) {
          return (
            <ProfileSignInScreen
              profile={active}
              error={current.error}
              busy={busy}
              onSignIn={() =>
                void runAction(() =>
                  current.fixedServer
                    ? shellHost.loginWeb(active.label)
                    : shellHost.loginNative(active.server, active.label),
                )
              }
            />
          );
        }

        if (current.fixedServer) {
          return (
            <WebLoginScreen
              hasProfiles={current.profiles.length > 0}
              error={current.error}
              busy={busy}
              onSubmit={(slug) => void runAction(() => shellHost.loginWeb(slug))}
            />
          );
        }

        return (
          <RegistrationScreen
            hasProfiles={current.profiles.length > 0}
            error={current.error}
            busy={busy}
            onSubmit={(server, tenantSlug) =>
              void runAction(() => shellHost.loginNative(server, tenantSlug))
            }
          />
        );
      }

      case "consent":
        return (
          <ConsentScreen
            clientName={current.consentClient}
            clientHost={current.consentClientHost}
            redirectHost={current.consentRedirectHost}
            redirectIsLoopback={current.consentRedirectIsLoopback}
            tenantSlug={current.consentTenantSlug}
            userDisplayName={current.consentUserDisplayName}
            userEmail={current.consentUserEmail}
            scopes={current.consentScopes}
            error={current.error}
            busy={busy}
            onDecide={(approved) =>
              void runAction(() => shellHost.decideConsent(approved))
            }
          />
        );

      case "ready":
        return (
          <View class="flex-1">
            {current.rootSurfaceId && (
              <NativePluginSurface
                surfaceId={current.rootSurfaceId}
                class="flex-1"
              />
            )}
          </View>
        );
    }
  };

  const hideRail = () =>
    !platform.desktop &&
    horizontalSizeClass() === "compact" &&
    Boolean(state().railHidden);

  return (
    <View class="flex-1 flex-row bg-background">
      {state().mode !== "consent" && state().profiles.length > 0 && !hideRail() && (
        <ProfileRail
          state={state}
          busy={busy}
          onSelect={(name) => void shellHost.selectProfile(name)}
          onAdd={() => void shellHost.addProfile()}
          onOpenSettings={() => settingsOpen.set(true)}
          onSignOut={() => void runAction(() => shellHost.logout())}
        />
      )}

      <View class="flex-1">{renderMainPane()}</View>

      <SettingsDialog
        open={settingsOpen()}
        onOpenChange={(open) => settingsOpen.set(open)}
        state={state}
        onUpdateTheme={(patch) => void shellHost.setTheme(patch)}
      />
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <ShellApp />
  </CanopyProvider>
));
