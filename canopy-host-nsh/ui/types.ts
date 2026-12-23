import { host } from "nsh";

export type ShellMode = "loading" | "login" | "consent" | "ready";
export type ProfileStatus = "loading" | "ready" | "signed-out";
export type ThemeAppearanceMode = "system" | "light" | "dark";
export type ThemeDensity = "default" | "compact";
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
  themeDensity: ThemeDensity;
  themeRadius: ThemeRadius;
  themeFontSize: number;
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
  { id: "neutral", name: "Neutral", swatch: "#e4e4e7", lightBg: "#ffffff", darkBg: "#09090b" },
  { id: "green", name: "Green", swatch: "#34d399", lightBg: "#ffffff", darkBg: "#09090b" },
  { id: "violet", name: "Violet", swatch: "#a78bfa", lightBg: "#ffffff", darkBg: "#09090b" },
  { id: "indigo", name: "Indigo", swatch: "#818cf8", lightBg: "#ffffff", darkBg: "#09090b" },
  { id: "blue", name: "Blue", swatch: "#60a5fa", lightBg: "#ffffff", darkBg: "#09090b" },
  { id: "amber", name: "Amber", swatch: "#f59e0b", lightBg: "#ffffff", darkBg: "#09090b" },
  { id: "rose", name: "Rose", swatch: "#fb7185", lightBg: "#ffffff", darkBg: "#09090b" },
];

export function normalizeShellState(raw?: Partial<ShellState> | null): ShellState {
  return {
    mode: raw?.mode ?? "loading",
    themeName: raw?.themeName ?? "Neutral",
    themeId: raw?.themeId ?? "neutral",
    themeAppearance: raw?.themeAppearance ?? "system",
    themeDensity: raw?.themeDensity ?? "default",
    themeRadius: raw?.themeRadius ?? "default",
    themeFontSize: raw?.themeFontSize ?? 16,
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
