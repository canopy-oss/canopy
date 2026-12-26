import { test as baseTest, expect } from "@playwright/test";
import { attachErrorTracker, attachVirtualPasskey } from "../fixtures/canopy";
import { startE2eStack } from "../fixtures/stack";

baseTest("zero-config passkey onboarding, sign-out, passkey sign-in, and reload persistence", async ({
  browser,
}) => {
  const running = await startE2eStack("zeroconf");

  try {
    const context = await browser.newContext();
    const page = await context.newPage();
    const tracker = attachErrorTracker(page);
    await attachVirtualPasskey(context, page);

    // 1. Open one-time passkey setup link and register with virtual authenticator.
    await page.goto(running.info.passkeySetupUrl, { waitUntil: "domcontentloaded" });
    await expect(page.getByRole("heading", { name: "Register a passkey" })).toBeVisible();
    await page.locator("#register-btn").click();

    // 2. Automatically redirects into the workspace shell on `/`.
    await expect(page.getByPlaceholder("Filter...")).toBeVisible({ timeout: 25_000 });

    // 3. Reload and confirm session persists.
    await page.reload({ waitUntil: "domcontentloaded" });
    await expect(page.getByPlaceholder("Filter...")).toBeVisible({ timeout: 25_000 });

    // 4. Sign out via account menu in ProfileRail, then sign back in using the registered passkey.
    await page.getByLabel(/Account menu for/i).click();
    await page.getByText("Sign out").click();

    await expect(page.getByRole("button", { name: /Sign in/i })).toBeVisible({ timeout: 15_000 });
    await page.getByRole("button", { name: /Sign in/i }).click();

    await expect(page.locator("#login-btn")).toBeVisible({ timeout: 15_000 });
    await page.locator("#login-btn").click();

    await expect(page.getByPlaceholder("Filter...")).toBeVisible({ timeout: 25_000 });

    tracker.assertClean();
    await context.close();
  } finally {
    await running.stop();
  }
});
