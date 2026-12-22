import { mount, nativeComponent, signal, View } from "nsh";
import { CanopyProvider, PLUGIN_SURFACE_COMPONENT } from "@canopy/plugin-sdk/client";
import { ConsentScreen } from "./components/ConsentScreen";
import { LoadingScreen } from "./components/LoadingScreen";
import {
  ProfileSignInScreen,
  RegistrationScreen,
  WebLoginScreen,
} from "./components/LoginScreen";
import { ProfileRail } from "./components/ProfileRail";
import { TopBar } from "./components/TopBar";
import { onShellState, shellHost } from "./host";
import { initialState, type ShellState } from "./types";

const NativePluginSurface = nativeComponent<{ surfaceId: string }, {}>(
  PLUGIN_SURFACE_COMPONENT,
  { props: ["surfaceId"] },
);

function ShellApp() {
  const state = signal<ShellState>(initialState());
  const busy = signal(false);

  onShellState((patch) => {
    state.set({ ...state(), ...patch });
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

  return (
    <View class="flex-1 flex-row bg-background">
      {state().profiles.length > 0 && (
        <ProfileRail
          profiles={() => state().profiles}
          selected={() => state().selectedProfile}
          onSelect={(name) => void shellHost.selectProfile(name)}
          onAdd={() => void shellHost.addProfile()}
        />
      )}

      <View class="flex-1">
        {state().profiles.length > 0 && (
          <TopBar
            class="h-14"
            state={state}
            busy={busy}
            showSignOut={state().mode === "ready"}
            onSelectTheme={(name) => void shellHost.setTheme(name)}
            onSignOut={() => void runAction(() => shellHost.logout())}
          />
        )}

        {renderMainPane()}
      </View>
    </View>
  );
}

mount(() => (
  <CanopyProvider>
    <ShellApp />
  </CanopyProvider>
));
