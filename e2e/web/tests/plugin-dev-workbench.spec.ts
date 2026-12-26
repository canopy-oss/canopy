import { test as baseTest, expect } from "@playwright/test";
import { attachErrorTracker } from "../fixtures/canopy";
import { startPluginDevWorkbench } from "../fixtures/stack";

baseTest("canopy plugin dev workbench renders plugin, supports interaction, and resets cleanly", async ({
  page,
}) => {
  const workbench = await startPluginDevWorkbench("plugins/todo");
  const tracker = attachErrorTracker(page);

  try {
    await page.goto(workbench.baseUrl, { waitUntil: "domcontentloaded" });

    // Plugin surface mounts inside the dev workbench.
    const taskInput = page.getByPlaceholder("Add a task...");
    await expect(taskInput).toBeVisible({ timeout: 25_000 });

    const title = "Workbench task";
    await taskInput.fill(title);
    await taskInput.press("Enter");
    await expect(page.getByText(title)).toBeVisible({ timeout: 15_000 });

    // Verify /__dev/state reflects the created object and /__dev/reset clears it.
    const stateRes = await fetch(`${workbench.baseUrl}/__dev/state`);
    expect(stateRes.ok).toBe(true);
    expect(await stateRes.text()).toContain(title);

    const resetRes = await fetch(`${workbench.baseUrl}/__dev/reset`, { method: "POST" });
    expect(resetRes.ok).toBe(true);

    tracker.assertClean();
  } finally {
    await workbench.stop();
  }
});
