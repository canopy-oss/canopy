import { host } from "nsh";

export type ShellMode = "loading" | "login" | "consent" | "ready";
export type ProfileStatus = "loading" | "ready" | "signed-out";
export type ThemeAppearanceMode = "system" | "light" | "dark";
export type ThemeRadius = "sharp" | "default" | "rounded";

export interface ProfileSummary {
  name: string;
  server: string;
  label: string;
  status: ProfileStatus;
}

export interface ShellUserSummary {
  id: string;
  displayName: string;
  email?: string | null;
  photoUrl?: string | null;
}

export interface ShellThemeOption {
  id: string;
  name: string;
  swatch: string;
  lightBg: string;
  darkBg: string;
}

export interface ShellState {
  mode: ShellMode;
  themeName: string;
  themeId: string;
  themeAppearance: ThemeAppearanceMode;
  themeRadius: ThemeRadius;
  themes: ShellThemeOption[];
  currentUser: ShellUserSummary | null;
  consentClient?: string | null;
  consentClientHost?: string | null;
  consentRedirectHost?: string | null;
  consentRedirectIsLoopback?: boolean;
  consentTenantSlug?: string | null;
  consentUserDisplayName?: string | null;
  consentUserEmail?: string | null;
  consentScopes?: string[];
  error?: string | null;
  fixedServer?: boolean;
  profiles: ProfileSummary[];
  selectedProfile?: string | null;
  rootSurfaceId?: string | null;
  railHidden?: boolean;
}

const DEFAULT_THEMES: ShellThemeOption[] = [
  { id: "forest", name: "Forest", swatch: "#34d399", lightBg: "#f6f8f7", darkBg: "#0f1412" },
  { id: "neutral", name: "Neutral", swatch: "#71717a", lightBg: "#fafafa", darkBg: "#09090b" },
  { id: "ocean", name: "Ocean", swatch: "#38bdf8", lightBg: "#f5f8fc", darkBg: "#0e1117" },
  { id: "indigo", name: "Indigo", swatch: "#818cf8", lightBg: "#f7f7fc", darkBg: "#10101a" },
  { id: "rose", name: "Rose", swatch: "#fb7185", lightBg: "#fbf7f8", darkBg: "#161012" },
  { id: "amber", name: "Amber", swatch: "#f59e0b", lightBg: "#faf8f5", darkBg: "#15120e" },
];

export function normalizeShellState(raw?: Partial<ShellState> | null): ShellState {
  return {
    mode: raw?.mode ?? "loading",
    themeName: raw?.themeName ?? "Forest",
    themeId: raw?.themeId ?? "forest",
    themeAppearance: raw?.themeAppearance ?? "dark",
    themeRadius: raw?.themeRadius ?? "default",
    themes: raw?.themes && raw.themes.length > 0 ? raw.themes : DEFAULT_THEMES,
    currentUser: raw?.currentUser ?? null,
    consentClient: raw?.consentClient ?? null,
    consentClientHost: raw?.consentClientHost ?? null,
    consentRedirectHost: raw?.consentRedirectHost ?? null,
    consentRedirectIsLoopback: raw?.consentRedirectIsLoopback ?? false,
    consentTenantSlug: raw?.consentTenantSlug ?? null,
    consentUserDisplayName: raw?.consentUserDisplayName ?? null,
    consentUserEmail: raw?.consentUserEmail ?? null,
    consentScopes: raw?.consentScopes ?? [],
    error: raw?.error ?? null,
    fixedServer: raw?.fixedServer ?? false,
    profiles: raw?.profiles ?? [],
    selectedProfile: raw?.selectedProfile ?? null,
    rootSurfaceId: raw?.rootSurfaceId ?? null,
    railHidden: raw?.railHidden ?? false,
  };
}

export function initialState(): ShellState {
  const params = host.params as Record<string, unknown> | undefined;
  const raw = params?.shell_state as Partial<ShellState> | undefined;

  return normalizeShellState(raw);
}
