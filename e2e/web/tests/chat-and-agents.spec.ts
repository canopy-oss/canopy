import {
  attachErrorTracker,
  expect,
  invokeRpcAsAdmin,
  loginViaOidc,
  test,
} from "../fixtures/canopy";

test("real-time multi-user chat and @mention ACP agent streaming reply", async ({
  browser,
  stack,
}) => {
  // Provision a fresh Chat space via admin RPC so both Alice and Bob land directly in it.
  const spaceName = `Live Chat ${Date.now()}`;
  const created = (await invokeRpcAsAdmin(stack, stack.rootInstanceId, "create", {
    name: spaceName,
    plugin_name: "@canopy/plugin-chat",
  })) as { plugin: { instance_id: string } };
  const chatInstanceId = created.plugin.instance_id;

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

    const aliceComposer = alicePage.getByPlaceholder("Message channel");
    const bobComposer = bobPage.getByPlaceholder("Message channel");

    await expect(aliceComposer).toBeVisible({ timeout: 20_000 });
    await expect(bobComposer).toBeVisible({ timeout: 20_000 });

    // 1. Alice sends a message -> Bob sees it live without reloading.
    const msgText = `Hello from Alice ${Date.now()}`;
    await aliceComposer.fill(msgText);
    await aliceComposer.press("Enter");

    await expect(alicePage.getByText(msgText)).toBeVisible({ timeout: 15_000 });
    await expect(bobPage.getByText(msgText)).toBeVisible({ timeout: 15_000 });

    // 2. Trigger an @mention of the embedded ACP agent and verify live UI update.
    const agentPrompt = `Summarize status ${Date.now()}`;
    await invokeRpcAsAdmin(stack, chatInstanceId, "send_message", {
      message: { type: "text", body: `@${stack.agentName} ${agentPrompt}` },
      mention_ids: [stack.agentId],
    });

    await expect(alicePage.getByText(agentPrompt, { exact: false })).toBeVisible({
      timeout: 15_000,
    });
    await expect(bobPage.getByText(agentPrompt, { exact: false })).toBeVisible({
      timeout: 15_000,
    });

    // Confirm the ACP session completed and produced the agent reply via the live API.
    await expect
      .poll(
        async () => {
          const sessionsRes = await fetch(
            `${stack.serverUrl}/api/agents/${stack.agentId}/sessions`,
            { headers: { Authorization: `Bearer ${stack.adminToken}` } },
          );
          const sessionsJson = (await sessionsRes.json()) as {
            sessions: { id: string; status: string }[];
          };
          const ready = sessionsJson.sessions.find((s) => s.status === "ready");
          if (!ready) return "";
          const trRes = await fetch(
            `${stack.serverUrl}/api/agents/sessions/${ready.id}/transcript`,
            { headers: { Authorization: `Bearer ${stack.adminToken}` } },
          );
          return await trRes.text();
        },
        { timeout: 20_000 },
      )
      .toContain("e2e-agent-reply:");

    aliceTracker.assertClean();
    bobTracker.assertClean();
  } finally {
    await aliceCtx.close();
    await bobCtx.close();
  }
});
