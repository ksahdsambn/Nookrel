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

test.describe("T048 Offboarding handover & Agent management UI", () => {
  test("previews and hands over tasks & Agents preserving attribution, pauses/resumes Agent, blocks project_admin credential issuance", async ({
    browser,
  }) => {
    const adminCtx = await browser.newContext();
    const page = await adminCtx.newPage();
    const origin = new URL(BASE).origin;

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      const sr = await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "T048 Team",
          admin_username: "admin48",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
      expect(sr.status()).toBe(201);
    }
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin48", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const adminCsrf = (await lr.json()).csrf_token as string;

    const suf = Date.now().toString().slice(-5);
    const bobUser = `bob48_${suf}`;
    const carolUser = `carol48_${suf}`;

    const bobUid = (
      await (
        await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
          data: { username: bobUser, password: "BobPassword123!" },
          headers: { "x-csrf-token": adminCsrf, origin },
        })
      ).json()
    ).user_uid as string;

    const carolUid = (
      await (
        await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
          data: { username: carolUser, password: "CarolPassword123!" },
          headers: { "x-csrf-token": adminCsrf, origin },
        })
      ).json()
    ).user_uid as string;

    // Create project, add bob (editor) and carol (project_admin)
    const puid = (
      await (
        await page.request.post(`${BASE}/api/v1/projects`, {
          data: { name: `OffboardProj-${suf}` },
          headers: { "x-csrf-token": adminCsrf, origin },
        })
      ).json()
    ).project.project_uid as string;

    await page.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      data: { subject_kind: "human", subject_uid: bobUid, role: "editor" },
      headers: { "x-csrf-token": adminCsrf, origin },
    });
    await page.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      data: { subject_kind: "human", subject_uid: carolUid, role: "project_admin" },
      headers: { "x-csrf-token": adminCsrf, origin },
    });

    // Bob creates a task assigned to himself
    const bobCtx = await browser.newContext();
    const bobPage = await bobCtx.newPage();
    const bobCsrf = (
      await (
        await bobPage.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: bobUser, password: "BobPassword123!" },
          headers: { origin },
        })
      ).json()
    ).csrf_token as string;

    const taskUid = (
      await (
        await bobPage.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
          data: { title: "Bob Handover Task", assignee_uid: bobUid },
          headers: { "x-csrf-token": bobCsrf, origin },
        })
      ).json()
    ).task_uid as string;
    await bobCtx.close();

    // Admin creates Agent owned by Bob
    const agentUid = (
      await (
        await page.request.post(`${BASE}/api/v1/agents`, {
          data: {
            display_name: `Bot-${suf}`,
            responsibility: "Automation",
            owner_user_uid: bobUid,
            rest_enabled: true,
          },
          headers: { "x-csrf-token": adminCsrf, origin },
        })
      ).json()
    ).agent_uid as string;

    // Admin opens /settings/members -> previews Bob offboarding -> hands over to Carol
    await page.goto(`${BASE}/settings/members`);
    await expect(page.getByTestId(`offboard-${bobUser.toLowerCase()}`)).toBeVisible();
    await page.getByTestId(`offboard-${bobUser.toLowerCase()}`).click();
    await expect(page.getByTestId("offboard-preview-panel")).toBeVisible();
    await expect(page.getByTestId("offboard-counts")).toContainText("1");
    await page.getByTestId("handover-to-select").selectOption(carolUid);
    await page.getByTestId("confirm-handover-btn").click();
    await expect(page.getByTestId("settings-info")).toBeVisible();

    // Verify original task created_by_uid is STILL Bob while assignee is now Carol
    const taskAfter = await (
      await page.request.get(`${BASE}/api/v1/projects/${puid}/tasks/${taskUid}`)
    ).json();
    expect(taskAfter.created_by_uid).toBe(bobUid);
    expect(taskAfter.assignee_uid).toBe(carolUid);

    // Switch to Agents tab -> verify T146 handover paused Agent for service-identity reconfirmation, reconfirm it, then pause & resume
    await page.getByTestId("settings-tab-agents").click();
    const row = page.getByTestId(`agent-row-${agentUid}`);
    await expect(row).toContainText(carolUser);
    await expect(page.getByTestId(`agent-reconfirm-badge-${agentUid}`)).toBeVisible();
    await expect(row).toContainText("paused");
    await page.getByTestId(`agent-reconfirm-btn-${agentUid}`).click();
    await expect(page.getByTestId(`agent-reconfirm-badge-${agentUid}`)).toHaveCount(0);
    await expect(row).toContainText("active");
    await page.getByTestId(`agent-pause-${agentUid}`).click();
    await expect(row).toContainText("paused");
    await page.getByTestId(`agent-resume-${agentUid}`).click();
    await expect(row).toContainText("active");
    await runAxe(page);

    // Switch to English & verify axe-core 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.getByTestId("settings-tab-agents")).toContainText("Agents");
    await runAxe(page);

    // Carol (project_admin, NOT root_admin) cannot issue global Agent credentials -> 403
    const carolCtx = await browser.newContext();
    const carolPage = await carolCtx.newPage();
    const carolCsrf = (
      await (
        await carolPage.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: carolUser, password: "CarolPassword123!" },
          headers: { origin },
        })
      ).json()
    ).csrf_token as string;
    const credResp = await carolPage.request.post(`${BASE}/api/v1/agents/${agentUid}/credentials`, {
      data: { label: "forbidden" },
      headers: { "x-csrf-token": carolCsrf, origin },
    });
    expect(credResp.status()).toBe(403);

    await carolCtx.close();
    await adminCtx.close();
  });
});
