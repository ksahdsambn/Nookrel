import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

async function runAxe(page: import("@playwright/test").Page) {
  await page.addScriptTag({ content: axeSource });
  const results = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run();
  });
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

test.describe("T044 Axum SSE real-time notifications, mute/read & zero leaked connections on leave", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("delivers live SSE notification without reload, supports mute/read-all, and cleans up SSE on page close", async ({
    browser,
  }) => {
    const aliceCtx = await browser.newContext();
    const alicePage = await aliceCtx.newPage();

    await alicePage.goto("/");
    await alicePage.fill("#nk-setup-token", initToken);
    await alicePage.fill("#nk-setup-team", "SSE Team");
    await alicePage.fill("#nk-setup-user", "sse_alice");
    await alicePage.fill("#nk-setup-pwd", "SseAlicePass!2026");
    await alicePage.getByRole("button", { name: "完成初始化" }).click();
    await alicePage.getByRole("button", { name: "前往登录" }).click();

    await alicePage.fill("#nk-login-id", "sse_alice");
    await alicePage.fill("#nk-login-pwd", "SseAlicePass!2026");
    await alicePage.getByRole("button", { name: "登录" }).click();
    await expect(alicePage).toHaveURL(/\/projects$/);

    const origin = new URL(alicePage.url()).origin;
    const stJson = await (await alicePage.request.get("/api/v1/auth/status")).json();
    const csrf = stJson.csrf_token as string;

    // Create project & member Bob
    const pResp = await alicePage.request.post("/api/v1/projects", {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: "T044 SSE Project" },
    });
    expect(pResp.status()).toBe(201);
    const puid = (await pResp.json()).project.project_uid as string;

    const uResp = await alicePage.request.post("/api/v1/auth/admin/users", {
      headers: { "x-csrf-token": csrf, origin },
      data: { username: "sse_bob", password: "SseBobPass!2026" },
    });
    expect(uResp.status()).toBe(201);
    const bobUid = (await uResp.json()).user_uid as string;

    const mResp = await alicePage.request.post(`/api/v1/projects/${puid}/members`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { subject_uid: bobUid, subject_kind: "human", role: "editor" },
    });
    expect(mResp.status()).toBe(200);

    // Bob logs in on a separate browser context (SSE connects automatically in AppShell!)
    const bobCtx = await browser.newContext();
    const bobPage = await bobCtx.newPage();
    await bobPage.goto("/");
    await bobPage.fill("#nk-login-id", "sse_bob");
    await bobPage.fill("#nk-login-pwd", "SseBobPass!2026");
    await bobPage.getByRole("button", { name: "登录" }).click();
    await expect(bobPage).toHaveURL(/\/projects$/);

    // Wait briefly for SSE to be established, verify >= 2 active SSE connections (Alice + Bob)
    await expect
      .poll(async () => {
        const m = await (await alicePage.request.get("/api/v1/events/metrics")).json();
        return m.active_sse_connections as number;
      })
      .toBeGreaterThanOrEqual(2);

    // Alice assigns a task to Bob -> Bob receives live SSE unread badge WITHOUT reloading!
    const tResp = await alicePage.request.post(`/api/v1/projects/${puid}/tasks`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { title: "Live SSE Assigned Task", assignee_uid: bobUid },
    });
    expect(tResp.status()).toBe(201);

    await expect(bobPage.getByTestId("notif-unread-badge")).toHaveText("1", { timeout: 10000 });

    // Bob opens notification drawer, checks a11y (zh-CN + en), toggles mute, marks all read
    await bobPage.getByTestId("tool-notifications").click();
    await expect(bobPage.getByTestId("notif-list")).toContainText("Live SSE Assigned Task");
    await runAxe(bobPage);

    await bobPage.getByTestId("notif-mute-toggle").check();
    await bobPage.getByTestId("notif-mark-all-btn").click();
    await expect(bobPage.getByTestId("notif-unread-badge")).toHaveCount(0);

    // Switch Bob to English and verify axe-core 0 violations
    await bobPage.getByTestId("tool-avatar").click();
    await bobPage.getByRole("button", { name: "English" }).click();
    await expect(bobPage.locator("html")).toHaveAttribute("lang", "en");
    await bobPage.getByTestId("tool-notifications").click();
    await runAxe(bobPage);

    // Close Bob's page -> active SSE connections MUST drop (no leaked connection on leave!)
    await bobCtx.close();
    await expect
      .poll(async () => {
        const m = await (await alicePage.request.get("/api/v1/events/metrics")).json();
        return m.active_sse_connections as number;
      })
      .toBe(1);

    await aliceCtx.close();
  });
});
