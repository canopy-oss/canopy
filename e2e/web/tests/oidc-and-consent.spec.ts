import crypto from "node:crypto";
import { expect, loginViaOidc, test } from "../fixtures/canopy";

test("OIDC sign-in, multi-tenant switching via ProfileRail, and OAuth 2.1 consent screen", async ({
  page,
  stack,
  tracker,
}) => {
  // 1. Sign into `acme` as Alice.
  await loginViaOidc(page, stack.serverUrl, "acme", "Alice Developer");
  await expect(page.getByText("acme", { exact: false }).first()).toBeVisible();

  // 2. Add `beta` workspace from ProfileRail and sign in.
  await page.getByRole("button", { name: "Add workspace" }).click();
  const tenantInput = page.getByLabel("Tenant");
  await expect(tenantInput).toBeVisible({ timeout: 15_000 });
  await tenantInput.fill("beta");
  await page.getByRole("button", { name: "Continue" }).click();

  await page.getByRole("button", { name: "Sign in as Alice Developer" }).click();
  await expect(page.getByPlaceholder("Filter...")).toBeVisible({ timeout: 25_000 });

  // 3. Drive the real browser `/authorize` -> `/oauth/consent` flow for `canopy-cli`.
  const verifier = crypto.randomBytes(32).toString("base64url");
  const challenge = crypto.createHash("sha256").update(verifier).digest("base64url");

  const authorizeUrl = new URL(`${stack.serverUrl}/authorize`);
  authorizeUrl.searchParams.set("response_type", "code");
  authorizeUrl.searchParams.set("client_id", "canopy-cli");
  authorizeUrl.searchParams.set("redirect_uri", "http://127.0.0.1:49152/callback");
  authorizeUrl.searchParams.set("scope", "api:read api:write");
  authorizeUrl.searchParams.set("resource", `${stack.serverUrl}/api`);
  authorizeUrl.searchParams.set("state", "pw-oauth-consent-state");
  authorizeUrl.searchParams.set("code_challenge", challenge);
  authorizeUrl.searchParams.set("code_challenge_method", "S256");
  authorizeUrl.searchParams.set("tenant", "acme");

  // Intercept the final loopback callback redirect so Chromium doesn't fail on a closed local port.
  let capturedCallbackUrl: string | null = null;
  await page.route("http://127.0.0.1:49152/**", async (route) => {
    capturedCallbackUrl = route.request().url();
    await route.fulfill({ status: 200, contentType: "text/plain", body: "ok" });
  });

  await page.goto(authorizeUrl.toString(), { waitUntil: "domcontentloaded" });
  await page.getByRole("button", { name: "Sign in as Alice Developer" }).click();

  // Consent screen rendered by NSH shell.
  await expect(page.getByText("Authorize Canopy CLI")).toBeVisible({ timeout: 20_000 });
  await expect(page.getByText("api:read, api:write")).toBeVisible();

  await page.getByRole("button", { name: "Approve" }).click();

  await expect
    .poll(() => capturedCallbackUrl, { timeout: 15_000 })
    .not.toBeNull();

  const callback = new URL(capturedCallbackUrl!);
  expect(callback.searchParams.get("state")).toBe("pw-oauth-consent-state");
  expect(callback.searchParams.get("code")).toBeTruthy();

  tracker.assertClean();
});
