import { expect, test } from "@playwright/test";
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

test.describe("T140 Bilingual Agent Task Dispatch Panel, Preflight, Remind & A11y", () => {
  test("verifies under-privileged preflight/submit block, offline warning, separate base/exec badges, remind persistence, duplicate warning, zh-CN/en & 390x844 axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap or login as root_admin and enforce zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        const sr = await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T140 Team",
            admin_username: "admin140",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin140", "admin139", "admin", "admin136", "admin119", "admin48"]) {
        const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (lr.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (
        await page.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string; user?: { user_uid: string } };
      const csrf = String(adminStatus.csrf_token ?? "");
      const ownerUid = adminStatus.user?.user_uid ?? "";
      expect(ownerUid).toBeTruthy();
      const adminHeaders = { origin, "X-CSRF-Token": csrf };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // 2. Create project and two Agents via /api/v1/agents/wizard
      const suf = Date.now().toString().slice(-6);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T140DispatchProj-${suf}`, description: "T140 dispatch E2E" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      const underprivRes = await page.request.post(`${BASE}/api/v1/agents/wizard`, {
        data: {
          display_name: `DocsOnlyBot-${suf}`,
          responsibility: "Read-only docs helper",
          owner_user_uid: ownerUid,
          project_grants: [
            {
              project_uid: projectUid,
              role: "viewer",
              granted_actions: ["docs"],
              allow_export: false,
              allow_delete_own: false,
            },
          ],
          rest_enabled: true,
          mcp_enabled: false,
          ttl_days: 30,
        },
        headers: adminHeaders,
      });
      expect(underprivRes.status(), await underprivRes.text()).toBe(201);
      const underprivUid = ((await underprivRes.json()) as { agent: { agent_uid: string } }).agent
        .agent_uid;

      const workerRes = await page.request.post(`${BASE}/api/v1/agents/wizard`, {
        data: {
          display_name: `OfflineWorker-${suf}`,
          responsibility: "Task and docs execution worker",
          owner_user_uid: ownerUid,
          project_grants: [
            {
              project_uid: projectUid,
              role: "editor",
              granted_actions: ["tasks", "docs"],
              allow_export: false,
              allow_delete_own: false,
            },
          ],
          rest_enabled: true,
          mcp_enabled: true,
          ttl_days: 90,
        },
        headers: adminHeaders,
      });
      expect(workerRes.status(), await workerRes.text()).toBe(201);
      const workerUid = ((await workerRes.json()) as { agent: { agent_uid: string } }).agent
        .agent_uid;

      // 3. Open project Tasks -> open Agent Dispatch panel
      await page.goto(`${BASE}/projects/${projectUid}/tasks`);
      await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-agent-dispatch-btn").click();
      await expect(page.getByTestId("agent-dispatch-panel")).toBeVisible({ timeout: 15000 });

      // 4. Preflight & submit against under-privileged agent requesting tasks + workbooks -> missing perms blocked!
      await page.getByTestId("dispatch-agent-select").selectOption(underprivUid);
      await page.getByTestId("dispatch-title-input").fill(`Workbook Sync ${suf}`);
      await page.getByTestId("dispatch-goal-input").fill("Update monthly budget workbook");
      await page.getByTestId("dispatch-cat-workbooks").check();

      const pfUnderP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches/preflight`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("dispatch-preflight-btn").click();
      expect((await pfUnderP).status()).toBe(200);
      await expect(page.getByTestId("dispatch-missing-perms")).toBeVisible();
      await expect(page.getByTestId("dispatch-missing-perms")).toContainText("workbooks");

      const submitUnderP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("dispatch-submit-btn").click();
      expect((await submitUnderP).status()).toBe(422);
      await expect(page.getByTestId("dispatch-error")).toBeVisible();
      await expect(page.getByTestId("dispatch-missing-perms")).toContainText("workbooks");

      // 5. Switch to authorized offline worker -> preflight shows offline warning -> submit succeeds!
      await page.getByTestId("dispatch-agent-select").selectOption(workerUid);
      await page.getByTestId("dispatch-cat-workbooks").uncheck();
      await page.getByTestId("dispatch-cat-docs").check();
      const dedupeKey = `renewal:srv-${suf}:2026-12`;
      await page.getByTestId("dispatch-title-input").fill(`Monthly Renewal Audit ${suf}`);
      await page.getByTestId("dispatch-goal-input").fill("Audit server renewal dates and prepare summary doc");
      await page.getByTestId("dispatch-due-input").fill("2026-12-28");
      await page.getByTestId("dispatch-resources-input").fill("doc-renewal-plan, tbl-servers");
      await page.getByTestId("dispatch-delivery-input").fill("Deliver markdown summary with verified totals");
      await page.getByTestId("dispatch-dedupe-input").fill(dedupeKey);

      const pfWorkerP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches/preflight`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("dispatch-preflight-btn").click();
      expect((await pfWorkerP).status()).toBe(200);
      await expect(page.getByTestId("dispatch-online-status")).toBeVisible();
      await expect(page.getByTestId("dispatch-online-status")).toContainText("离线保持等待接单");

      const submitOkP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("dispatch-submit-btn").click();
      const submitOkResp = await submitOkP;
      expect(submitOkResp.status(), await submitOkResp.text()).toBe(201);
      const dispatched = (await submitOkResp.json()) as {
        task_uid: string;
        task_status: string;
        execution_state: string;
      };
      const taskUid = dispatched.task_uid;
      expect(dispatched.task_status).toBe("todo");
      expect(dispatched.execution_state).toBe("waiting_pickup");

      // Verify separate base status & execution status badges
      await expect(page.getByTestId("agent-dispatch-list")).toBeVisible();
      await expect(page.getByTestId(`dispatch-row-${taskUid}`)).toBeVisible();
      await expect(page.getByTestId(`dispatch-base-status-${taskUid}`)).toHaveAttribute(
        "data-base-status",
        "todo",
      );
      await expect(page.getByTestId(`dispatch-exec-status-${taskUid}`)).toHaveAttribute(
        "data-exec-status",
        "waiting_pickup",
      );

      // 6. Click Remind -> count increments to 1 and persists after page.reload()
      const remindP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches/${taskUid}/remind`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`dispatch-remind-${taskUid}`).click();
      expect((await remindP).status()).toBe(200);
      await expect(page.getByTestId(`dispatch-remind-count-${taskUid}`)).toHaveText("1");

      await page.reload();
      await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-agent-dispatch-btn").click();
      await expect(page.getByTestId(`dispatch-row-${taskUid}`)).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`dispatch-remind-count-${taskUid}`)).toHaveText("1");

      // 7. Submit duplicate with same dedupe_key -> 409 DUPLICATE_AGENT_TASK + duplicate warning UI!
      await page.getByTestId("dispatch-agent-select").selectOption(workerUid);
      await page.getByTestId("dispatch-title-input").fill(`Duplicate Audit ${suf}`);
      await page.getByTestId("dispatch-goal-input").fill("Duplicate check with same dedupe key");
      await page.getByTestId("dispatch-dedupe-input").fill(dedupeKey);

      const dupSubmitP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("dispatch-submit-btn").click();
      expect((await dupSubmitP).status()).toBe(409);
      await expect(page.getByTestId("dispatch-duplicate-warning")).toBeVisible();
      await expect(page.getByTestId("dispatch-confirm-duplicate")).toBeVisible();

      // 8. Bilingual zh-CN -> en + desktop & 390x844 mobile axe-core 0 violations
      await runAxe(page);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("open-agent-dispatch-btn")).toHaveText("Agent Dispatch");
      await expect(page.getByTestId(`dispatch-exec-status-${taskUid}`)).toContainText(
        "Waiting for Pickup",
      );
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("agent-dispatch-panel")).toBeVisible();
      await runAxe(page);
    } finally {
      await ctx.close();
    }
  });
});
