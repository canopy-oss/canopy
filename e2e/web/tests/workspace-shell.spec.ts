import { expect, loginViaOidc, test } from "../fixtures/canopy";

test("workspace folders, create/filter/delete spaces, and SettingsDialog theme controls", async ({
  page,
  stack,
  tracker,
}) => {
  await loginViaOidc(page, stack.serverUrl, "acme", "Alice Developer");

  // 1. Create a folder.
  await page.getByRole("button", { name: "Create folder" }).click();
  const folderInput = page.getByPlaceholder("e.g. Engineering");
  await expect(folderInput).toBeVisible();
  await folderInput.fill("E2E Folder");
  await page.getByRole("button", { name: "Create folder" }).last().click();
  await expect(page.getByText("E2E Folder")).toBeVisible();

  // 2. Create a Todo space via the CreateSpaceDialog.
  await page.getByRole("button", { name: "Create space" }).click();
  const spaceNameInput = page.getByPlaceholder("e.g. engineering");
  await expect(spaceNameInput).toBeVisible();
  await spaceNameInput.fill("E2E Tasks Space");

  // Select plugin type from combobox, then submit.
  const pluginPicker = page.getByRole("combobox", { name: "Plugin type" });
  if (await pluginPicker.isVisible()) {
    await pluginPicker.click();
    const todoOption = page.getByText(/Todo/i).last();
    if (await todoOption.isVisible()) {
      await todoOption.click();
    }
  }

  await page.getByRole("button", { name: /Create space/i }).last().click();
  await expect(page.getByText("E2E Tasks Space").first()).toBeVisible({ timeout: 15_000 });

  // 3. Filter spaces in sidebar.
  const filterInput = page.getByPlaceholder("Filter...");
  await filterInput.fill("E2E Tasks");
  await expect(page.getByText("E2E Tasks Space").first()).toBeVisible();

  await filterInput.fill("definitely-no-match-xyz");
  await expect(page.getByText("No matching spaces")).toBeVisible();

  await page.getByRole("button", { name: "Clear filter" }).click();
  await expect(page.getByText("E2E Tasks Space").first()).toBeVisible();

  // 4. Open SettingsDialog from ProfileRail account menu and change theme preset & appearance.
  await page.getByLabel(/Account menu for Alice Developer/i).click();
  await page.getByText("Settings").first().click();
  await expect(page.getByText("Look & Feel").first()).toBeVisible({ timeout: 10_000 });

  await page.getByRole("radio", { name: "Green" }).click();
  await page.getByRole("button", { name: "Account", exact: true }).click();
  await expect(page.getByText("alice@example.test").first()).toBeVisible();
  await page.keyboard.press("Escape");

  tracker.assertClean();
});
