import {
  attachErrorTracker,
  expect,
  invokeRpcAsAdmin,
  loginViaOidc,
  test,
} from "../fixtures/canopy";

test("multi-user todo creation, completion, real-time sync, and persistence", async ({
  browser,
  stack,
}) => {
  const spaceName = `Live Todos ${Date.now()}`;
  await invokeRpcAsAdmin(stack, stack.rootInstanceId, "create", {
    name: spaceName,
    plugin_name: "@canopy/plugin-todo",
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

    const taskInput = alicePage.getByPlaceholder("Add a task...");
    await expect(taskInput).toBeVisible({ timeout: 20_000 });
    await expect(bobPage.getByPlaceholder("Add a task...")).toBeVisible({ timeout: 20_000 });

    // 1. Alice creates a task -> Bob sees it live.
    const title = `Ship preview release ${Date.now()}`;
    await taskInput.fill(title);
    await taskInput.press("Enter");

    await expect(alicePage.getByText(title)).toBeVisible({ timeout: 15_000 });
    await expect(bobPage.getByText(title)).toBeVisible({ timeout: 15_000 });

    // 2. Bob toggles completion -> persisted across reload.
    await bobPage.getByRole("checkbox", { name: new RegExp(`Mark ${title}`, "i") }).click();

    await alicePage.reload({ waitUntil: "domcontentloaded" });
    await expect(alicePage.getByPlaceholder("Filter...")).toBeVisible({ timeout: 25_000 });
    await alicePage.getByText(spaceName).first().click();
    await expect(alicePage.getByText(title)).toBeVisible({ timeout: 15_000 });

    aliceTracker.assertClean();
    bobTracker.assertClean();
  } finally {
    await aliceCtx.close();
    await bobCtx.close();
  }
});
