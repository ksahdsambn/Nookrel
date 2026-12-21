import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const BASE = process.env.NOOKREL_E2E_BASE_URL ?? "http://127.0.0.1:18080";
const INIT_TOKEN = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

async function runAxe(page: import("@playwright/test").Page) {
  await page.addScriptTag({ content: axeSource });
  const results = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run();
  });
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

async function ensureAdmin(page: import("@playwright/test").Page) {
  const statusResp = await page.request.get(`${BASE}/api/v1/auth/status`);
  const st = await statusResp.json();
  if (!st.initialized) {
    const setupResp = await page.request.post(`${BASE}/api/v1/auth/setup`, {
      data: {
        init_token: INIT_TOKEN,
        team_name: "T047 Team",
        admin_username: "admin47",
        admin_password: "AdminPassword123!",
      },
      headers: { origin: new URL(BASE).origin },
    });
    expect(setupResp.status()).toBe(201);
  }
  const loginResp = await page.request.post(`${BASE}/api/v1/auth/login`, {
    data: { identifier: "admin47", password: "AdminPassword123!" },
    headers: { origin: new URL(BASE).origin },
  });
  expect(loginResp.status()).toBe(200);
  const body = await loginResp.json();
  return body.csrf_token as string;
}

test.describe("T047 Personal workspace (Mine)", () => {
  test("changes default home, completes task in-place, separates subtasks, invalidates revoked favorite, 0 axe violations", async ({
    browser,
  }) => {
    const adminCtx = await browser.newContext();
    const adminPage = await adminCtx.newPage();
    const adminCsrf = await ensureAdmin(adminPage);
    const origin = new URL(BASE).origin;

    // Create member bob47
    const suffix = Date.now().toString().slice(-5);
    const bobUser = `bob47_${suffix}`;
    const uResp = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
      data: { username: bobUser, password: "BobPassword123!" },
      headers: { "x-csrf-token": adminCsrf, origin },
    });
    expect(uResp.status()).toBe(201);
    const bobUid = (await uResp.json()).user_uid as string;

    // Create project & add bob as editor
    const pResp = await adminPage.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `MineProj-${suffix}`, timezone: "UTC" },
      headers: { "x-csrf-token": adminCsrf, origin },
    });
    expect(pResp.status()).toBe(201);
    const puid = (await pResp.json()).project.project_uid as string;

    const mResp = await adminPage.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      data: { subject_kind: "human", subject_uid: bobUid, role: "editor" },
      headers: { "x-csrf-token": adminCsrf, origin },
    });
    expect(mResp.status()).toBe(200);

    // Bob logs in and visits /mine
    const bobCtx = await browser.newContext();
    const bobPage = await bobCtx.newPage();
    const bobLogin = await bobPage.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: bobUser, password: "BobPassword123!" },
      headers: { origin },
    });
    expect(bobLogin.status()).toBe(200);
    const bobCsrf = (await bobLogin.json()).csrf_token as string;

    // Bob stars project & creates top task + subtask assigned to bob
    await bobPage.request.post(`${BASE}/api/v1/projects/${puid}/personal`, {
      data: { starred: true, record_visit: true },
      headers: { "x-csrf-token": bobCsrf, origin },
    });

    const todayStr = new Date().toISOString().slice(0, 10);
    const t1Resp = await bobPage.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
      data: { title: "Bob Top Task", assignee_uid: bobUid, due_date: todayStr },
      headers: { "x-csrf-token": bobCsrf, origin },
    });
    expect(t1Resp.status()).toBe(201);
    const t1Uid = (await t1Resp.json()).task_uid as string;

    const subResp = await bobPage.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
      data: {
        title: "Bob Isolated Subtask",
        parent_task_uid: t1Uid,
        assignee_uid: bobUid,
        due_date: todayStr,
      },
      headers: { "x-csrf-token": bobCsrf, origin },
    });
    expect(subResp.status()).toBe(201);

    // Navigate to /mine
    await bobPage.goto(`${BASE}/mine`);
    await expect(bobPage.getByTestId("mine-workspace")).toBeVisible();

    // Verify counts & subtask separation
    await expect(bobPage.getByTestId("mine-tab-assigned")).toContainText("(1)");
    await expect(bobPage.getByTestId("mine-tab-subtasks")).toContainText("(1)");
    await expect(bobPage.getByTestId("mine-task-list")).toContainText("Bob Top Task");
    await expect(bobPage.getByTestId("mine-task-list")).not.toContainText("Bob Isolated Subtask");

    await bobPage.getByTestId("mine-tab-subtasks").click();
    await expect(bobPage.getByTestId("mine-task-list")).toContainText("Bob Isolated Subtask");

    // Change default home to mine
    await bobPage.getByTestId("mine-home-mine").click();
    await expect(bobPage.getByTestId("mine-home-mine")).toHaveAttribute("aria-pressed", "true");

    // Complete top task in-place
    await bobPage.getByTestId("mine-tab-assigned").click();
    await bobPage.getByTestId(`mine-complete-${t1Uid}`).click();
    await expect(bobPage.getByTestId("mine-tab-assigned")).toContainText("(0)");
    await expect(bobPage.getByTestId("mine-tab-done")).toContainText("(1)");

    // Axe-core zh-CN check
    await runAxe(bobPage);

    // Admin revokes bob from project -> bob reloads /mine -> favorite is disabled & invalid!
    const revResp = await adminPage.request.post(
      `${BASE}/api/v1/projects/${puid}/members/remove`,
      { data: { subject_uid: bobUid }, headers: { "x-csrf-token": adminCsrf, origin } },
    );
    expect(revResp.status()).toBe(200);

    await bobPage.reload();
    await expect(bobPage.getByTestId("mine-workspace")).toBeVisible();
    const invalidFav = bobPage.getByTestId(`mine-fav-invalid-${puid}`);
    await expect(invalidFav).toBeVisible();
    await expect(invalidFav).toBeDisabled();
    await expect(bobPage.getByTestId("mine-tab-subtasks")).toContainText("(0)");

    // Switch to English & verify axe-core 0 violations
    await bobPage.getByTestId("tool-avatar").click();
    await bobPage.getByRole("button", { name: "English" }).click();
    await expect(bobPage.getByTestId("mine-tab-subtasks")).toContainText("My subtasks");
    await runAxe(bobPage);

    await bobCtx.close();
    await adminCtx.close();
  });
});
