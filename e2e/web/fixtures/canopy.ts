import {
  test as base,
  expect,
  type BrowserContext,
  type CDPSession,
  type Page,
} from "@playwright/test";
import { startE2eStack, type FullStackInfo } from "./stack";

export interface PageErrorTracker {
  pageErrors: string[];
  consoleErrors: string[];
  serverErrors: string[];
  assertClean: () => void;
}

export function attachErrorTracker(page: Page): PageErrorTracker {
  const tracker: PageErrorTracker = {
    pageErrors: [],
    consoleErrors: [],
    serverErrors: [],
    assertClean() {
      expect(
        tracker.pageErrors,
        `Uncaught page errors: ${tracker.pageErrors.join("\n")}`,
      ).toEqual([]);
      expect(
        tracker.consoleErrors,
        `Console errors: ${tracker.consoleErrors.join("\n")}`,
      ).toEqual([]);
      expect(
        tracker.serverErrors,
        `Unexpected 5xx responses: ${tracker.serverErrors.join("\n")}`,
      ).toEqual([]);
    },
  };

  page.on("pageerror", (err) => {
    tracker.pageErrors.push(err.message || String(err));
  });

  page.on("console", (msg) => {
    if (msg.type() === "error") {
      const text = msg.text();
      const locUrl = msg.location()?.url ?? "";

      // Expected 404s for optional avatar photos (e.g. local passkey users) or browser favicon probes.
      if (
        text.includes("404 (Not Found)") &&
        (locUrl.endsWith("/photo") || locUrl.endsWith("/favicon.ico") || locUrl === "")
      ) {
        return;
      }

      tracker.consoleErrors.push(text);
    }
  });

  page.on("response", (resp) => {
    if (resp.status() >= 500) {
      tracker.serverErrors.push(`${resp.status()} ${resp.url()}`);
    }
  });

  return tracker;
}

export async function attachVirtualPasskey(
  context: BrowserContext,
  page: Page,
): Promise<CDPSession> {
  const cdp = await context.newCDPSession(page);

  await cdp.send("WebAuthn.enable", { enableUI: false });
  await cdp.send("WebAuthn.addVirtualAuthenticator", {
    options: {
      protocol: "ctap2",
      transport: "internal",
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
    },
  });

  return cdp;
}

export type PersonaName =
  | "Alice Developer"
  | "Bob Builder"
  | "Charlie Designer"
  | "Diana QA";

export async function loginViaOidc(
  page: Page,
  serverUrl: string,
  tenantSlug: string,
  persona: PersonaName,
): Promise<void> {
  await page.goto(serverUrl, { waitUntil: "domcontentloaded" });

  // Wait for NSH WASM shell login screen to render.
  const tenantInput = page.getByLabel("Tenant");
  await expect(tenantInput).toBeVisible({ timeout: 25_000 });

  await tenantInput.fill(tenantSlug);
  await page.getByRole("button", { name: "Continue" }).click();

  // Embedded OIDC IdP persona chooser page.
  const idpButton = page.getByRole("button", { name: `Sign in as ${persona}` });
  await expect(idpButton).toBeVisible({ timeout: 15_000 });
  await idpButton.click();

  // Wait for workspace sidebar filter input (proves root workspace plugin booted and connected).
  await expect(page.getByPlaceholder("Filter...")).toBeVisible({
    timeout: 25_000,
  });
}

export async function invokeRpcAsAdmin(
  stack: FullStackInfo,
  instanceId: string,
  fn: string,
  data: Record<string, unknown> = {},
): Promise<unknown> {
  const res = await fetch(`${stack.serverUrl}/api/rpc/${instanceId}`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${stack.adminToken}`,
      "Content-Type": "application/json",
      "Idempotency-Key": `pw-${Date.now()}-${Math.random().toString(36).slice(2)}`,
    },
    body: JSON.stringify({ function: fn, data }),
  });

  if (!res.ok) {
    throw new Error(`RPC ${fn} failed (${res.status}): ${await res.text()}`);
  }

  const json = (await res.json()) as { data?: unknown };
  return json.data;
}

export const test = base.extend<
  { tracker: PageErrorTracker },
  { stack: FullStackInfo }
>({
  stack: [
    async ({}, use) => {
      const running = await startE2eStack("full");
      await use(running.info);
      await running.stop();
    },
    { scope: "worker" },
  ],
  tracker: async ({ page }, use) => {
    const tracker = attachErrorTracker(page);
    await use(tracker);
    tracker.assertClean();
  },
});

export { expect };
