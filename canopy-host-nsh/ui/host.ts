import { host } from "nsh";
import type {
  ShellState,
  ThemeAppearanceMode,
  ThemeDensity,
  ThemeRadius,
} from "./types";

export interface ThemePatch {
  name?: string;
  appearance?: ThemeAppearanceMode;
  density?: ThemeDensity;
  radius?: ThemeRadius;
  fontSize?: number;
}

export function onShellState(handler: (patch: Partial<ShellState>) => void): void {
  host.on("canopy.shell.state", (patch: unknown) => {
    handler(patch as Partial<ShellState>);
  });
}

export const shellHost = {
  setTheme: (patch: ThemePatch) => host.call("canopy.shell.setTheme", patch),
  selectProfile: (name: string) => host.call("canopy.shell.selectProfile", { name }),
  addProfile: () => host.call("canopy.shell.addProfile", {}),
  logout: () => host.call("canopy.shell.logout", {}),
  loginWeb: (tenantSlug: string) => host.call("canopy.shell.login", { tenantSlug }),
  loginNative: (server: string, tenantSlug: string) =>
    host.call("canopy.shell.login", { server, tenantSlug }),
  decideConsent: (approved: boolean) => host.call("canopy.shell.consent", { approved }),
};
