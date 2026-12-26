import {
  attachErrorTracker,
  expect,
  invokeRpcAsAdmin,
  loginViaOidc,
  test,
} from "../fixtures/canopy";

test("live collaborative Loro CRDT document editing across two users and reload persistence", async ({
  browser,
  stack,
}) => {
  const spaceName = `Live Doc ${Date.now()}`;
  await invokeRpcAsAdmin(stack, stack.rootInstanceId, "create", {
    name: spaceName,
    plugin_name: "@canopy/plugin-document",
  });

  const aliceCtx = await browser.newContext();
  const bobCtx = await browser.newContext();
  const alicePage = await aliceCtx.newPage();
  const bobPage = await bobCtx.newPage();

  const aliceTracker = attachErrorTracker(alicePage);
  const bobTracker = attachErrorTracker(bobPage);

  try {
    await Promise.all([
      loginViaOidc(alicePage, stack.serverUrl, "acme", "Alice Developer"),
      loginViaOidc(bobPage, stack.serverUrl, "acme", "Bob Builder"),
    ]);

    await alicePage.getByText(spaceName).first().click();
    await bobPage.getByText(spaceName).first().click();

    const aliceTitle = alicePage.getByPlaceholder("Untitled Document");
    const bobTitle = bobPage.getByPlaceholder("Untitled Document");

    await expect(aliceTitle).toBeVisible({ timeout: 20_000 });
    await expect(bobTitle).toBeVisible({ timeout: 20_000 });

    // 1. Alice edits the collaborative title -> Bob receives it over Loro CRDT WebSocket.
    const docTitle = `Preview Launch Spec ${Date.now()}`;
    await aliceTitle.click();
    await aliceTitle.fill(docTitle);

    await expect(bobTitle).toHaveValue(docTitle, { timeout: 15_000 });

    // 2. Reload Bob's tab and confirm CRDT snapshot persisted.
    await bobPage.reload({ waitUntil: "domcontentloaded" });
    await expect(bobPage.getByPlaceholder("Filter...")).toBeVisible({ timeout: 25_000 });
    await bobPage.getByText(spaceName).first().click();
    await expect(bobPage.getByPlaceholder("Untitled Document")).toHaveValue(docTitle, {
      timeout: 20_000,
    });

    aliceTracker.assertClean();
    bobTracker.assertClean();
  } finally {
    await aliceCtx.close();
    await bobCtx.close();
  }
});
