import { host } from "nsh";

export type ShellMode = "loading" | "login" | "consent" | "ready";
export type ProfileStatus = "loading" | "ready" | "signed-out";

export interface ProfileSummary {
  name: string;
  server: string;
  label: string;
  status: ProfileStatus;
}

export interface ShellState {
  mode: ShellMode;
  themeName: string;
  themes: string[];
  userLabel?: string;
  consentClient?: string;
  consentScopes?: string[];
  error?: string | null;
  fixedServer?: boolean;
  profiles: ProfileSummary[];
  selectedProfile?: string | null;
  rootSurfaceId?: string | null;
}

export function initialState(): ShellState {
  const params = host.params as Record<string, unknown> | undefined;
  const raw = params?.shell_state as Partial<ShellState> | undefined;

  return {
    mode: raw?.mode ?? "loading",
    themeName: raw?.themeName ?? "Canopy Forest",
    themes: raw?.themes ?? ["Canopy Forest", "Canopy Midnight", "Canopy Paper"],
    userLabel: raw?.userLabel,
    consentClient: raw?.consentClient,
    consentScopes: raw?.consentScopes ?? [],
    error: raw?.error ?? null,
    fixedServer: raw?.fixedServer ?? false,
    profiles: raw?.profiles ?? [],
    selectedProfile: raw?.selectedProfile ?? null,
    rootSurfaceId: raw?.rootSurfaceId ?? null,
  };
}
