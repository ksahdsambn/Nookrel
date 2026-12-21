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

test.describe("T128 Project Home AI Summary, Progress Weekly Report & Risk Analysis, and 6-Resource Full Workspace Planner", () => {
  test("verifies one-shot 6-resource full workspace plan (preview/cancel/commit/cross-links), Project Home ai_summary refresh/sources/to-tasks/to-doc, Progress weekly report & read-only risk analysis preserving manual health_status, bilingual zh-CN/en & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const adminPage = await adminCtx.newPage();
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin ONLY to provision an isolated per-spec user with can_create_project = true
      const st0 = await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await adminPage.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T128 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin128", "admin127", "admin126"]) {
        const res = await adminPage.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (res.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      const suf = Date.now().toString().slice(-5);
      const specUser = `e2e128_${suf}`;
      const createUserRes = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: specUser, password: "SpecPassword123!" },
        headers: adminHeaders,
      });
      expect(createUserRes.status(), await createUserRes.text()).toBe(201);
      const createdUserBody = (await createUserRes.json()) as {
        user_uid?: string;
        user?: { user_uid?: string };
      };
      const specUserUid = createdUserBody.user_uid ?? createdUserBody.user?.user_uid ?? "";
      expect(specUserUid).toBeTruthy();

      const grantRes = await adminPage.request.post(`${BASE}/api/v1/admin/members/role`, {
        data: { target_user_uid: specUserUid, can_create_project: true },
        headers: adminHeaders,
      });
      expect(grantRes.status(), await grantRes.text()).toBe(200);

      // Login as specUser, clear must_change_password, re-login, set zh-CN
      const userLoginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword123!" },
        headers: { origin },
      });
      expect(userLoginRes.status(), await userLoginRes.text()).toBe(200);
      const initStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const pwRes = await page.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: {
          current_password: "SpecPassword123!",
          new_password: "SpecPassword456!",
        },
        headers: { origin, "X-CSRF-Token": String(initStatus.csrf_token ?? "") },
      });
      expect(pwRes.status(), await pwRes.text()).toBe(200);

      const reloginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword456!" },
        headers: { origin },
      });
      expect(reloginRes.status(), await reloginRes.text()).toBe(200);
      const userStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const headers = { origin, "X-CSRF-Token": String(userStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // 2. Consolidated One-Shot 6-Resource Full Workspace Planning via UI
      await page.goto(`${BASE}/projects`);
      await expect(page.getByTestId("open-ai-planner-btn")).toBeVisible();
      await page.getByTestId("open-ai-planner-btn").click();
      await expect(page.getByTestId("ai-project-planner-modal")).toBeVisible();

      const wsName = `T128FullWs-${suf}`;
      await page.getByTestId("ai-planner-full-workspace-toggle").check();
      await page
        .getByTestId("ai-planner-prompt")
        .fill("搭建企业服务器资产与季度预算交付工作区，含任务、方案文档、收支台账表和预算工作簿");
      await page.getByTestId("ai-planner-name").fill(wsName);
      await page.getByTestId("ai-planner-template").selectOption("asset_management");
      await page.getByTestId("ai-planner-preview-btn").click();

      await expect(page.getByTestId("ai-ws-plan-preview")).toBeVisible();
      await expect(page.getByTestId("ai-ws-draft-name")).toContainText(wsName);

      // Cancel 1 optional task item in preview to verify per-item cancel
      const wsCheckboxes = page.locator('[data-testid^="ai-ws-toggle-tsk-"]');
      expect(await wsCheckboxes.count()).toBeGreaterThan(1);
      await wsCheckboxes.last().uncheck();

      // Commit full 6-resource workspace
      const commitP = page.waitForResponse(
        (r) => r.url().includes("/ai/full-workspace-plans/") && r.url().endsWith("/commit"),
      );
      await page.getByTestId("ai-ws-commit-btn").click();
      const commitResp = await commitP;
      expect(commitResp.status()).toBe(200);
      const commitJson = (await commitResp.json()) as {
        workspace_plan: { created_project_uid: string; cross_links: unknown[] };
      };
      const projectUid = commitJson.workspace_plan.created_project_uid;
      expect(projectUid).toBeTruthy();

      await expect(page.getByTestId("ai-ws-open-project-btn")).toBeVisible();
      await runAxe(page);

      // Verify all resource types were created in the new project
      const [tasksRes, docsRes, tablesRes, wbsRes] = await Promise.all([
        page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/workspace`),
        page.request.get(`${BASE}/api/v1/projects/${projectUid}/docs`),
        page.request.get(`${BASE}/api/v1/projects/${projectUid}/tables`),
        page.request.get(`${BASE}/api/v1/projects/${projectUid}/workbooks`),
      ]);
      expect(((await tasksRes.json()) as { tasks: unknown[] }).tasks.length).toBeGreaterThan(0);
      expect(((await docsRes.json()) as { documents: unknown[] }).documents.length).toBeGreaterThan(0);
      expect(((await tablesRes.json()) as { tables: unknown[] }).tables.length).toBeGreaterThan(0);
      expect(((await wbsRes.json()) as { workbooks: unknown[] }).workbooks.length).toBeGreaterThan(0);

      // Seed a blocked + overdue task so Home Summary & Risk Analysis detect concrete risks
      const blockedTaskRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tasks`,
        {
          data: {
            title: `核心网关证书逾期风险-${suf}`,
            status: "blocked",
            due_date: "2025-01-15",
          },
          headers,
        },
      );
      expect(blockedTaskRes.status(), await blockedTaskRes.text()).toBe(201);

      // 3. Project Home AI Summary (ai_summary module auto-placed by the 6-resource workspace planner!)
      await page.getByTestId("ai-ws-open-project-btn").click();
      await expect(page.getByTestId("project-title")).toContainText(wsName);
      await expect(page.getByTestId("ai-home-summary-card")).toBeVisible();

      await page.getByTestId("ai-home-refresh-btn").click();
      await expect(page.getByTestId("ai-home-content")).toBeVisible();
      await expect(page.getByTestId("ai-home-scope-badge")).toBeVisible();

      await page.getByTestId("ai-home-sources-toggle-btn").click();
      await expect(page.getByTestId("ai-home-sources-panel")).toBeVisible();

      await page.getByTestId("ai-home-to-tasks-btn").click();
      await expect(page.getByTestId("ai-home-plan-created")).toBeVisible();

      await page.getByTestId("ai-home-to-doc-btn").click();
      await expect(page.getByTestId("ai-home-plan-created")).toBeVisible();

      await runAxe(page);

      // 4. Progress Weekly Report & Read-Only Risk Analysis (NEVER modifies manual health_status!)
      const projBeforeRisk = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}`)
      ).json()) as { project: { health_status: string } };
      const manualHealthBefore = projBeforeRisk.project.health_status;

      await page.goto(`${BASE}/projects/${projectUid}/progress`);
      await expect(page.getByTestId("progress-ai-insights-open-btn")).toBeVisible();
      await page.getByTestId("progress-ai-insights-open-btn").click();
      await expect(page.getByTestId("ai-progress-insights-panel")).toBeVisible();

      await page.getByTestId("ai-progress-weekly-btn").click();
      await expect(page.getByTestId("ai-weekly-report-card")).toBeVisible();
      await expect(page.getByTestId("ai-weekly-sources-count")).toBeVisible();

      await page.getByTestId("ai-progress-risk-btn").click();
      await expect(page.getByTestId("ai-risk-analysis-card")).toBeVisible();
      await expect(page.getByTestId("ai-risk-readonly-badge")).toContainText(manualHealthBefore);
      await expect(page.getByTestId("ai-risk-list")).toBeVisible();

      // Verify project.health_status was NEVER overwritten by risk analysis
      const projAfterRisk = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}`)
      ).json()) as { project: { health_status: string } };
      expect(projAfterRisk.project.health_status).toBe(manualHealthBefore);

      // Preview follow-up tasks from risks
      await page.getByTestId("ai-risk-to-tasks-btn").click();
      await expect(page.getByTestId("ai-risk-plan-created")).toBeVisible();

      await runAxe(page);

      // 5. Switch specUser to English, verify bilingual UI & axe 0 violations (desktop + 390x844 narrow)
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers,
      });
      await page.goto(`${BASE}/projects/${projectUid}/progress`);
      await expect(page.getByTestId("progress-ai-insights-open-btn")).toContainText(
        "AI Weekly Report & Risk Analysis",
      );
      await page.getByTestId("progress-ai-insights-open-btn").click();
      await expect(page.getByTestId("ai-progress-insights-panel")).toContainText(
        "AI Progress Weekly Report & Read-Only Risk Analysis",
      );
      await page.getByTestId("ai-progress-risk-btn").click();
      await expect(page.getByTestId("ai-risk-readonly-badge")).toContainText(
        "Manual Health Status Untouched",
      );

      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await runAxe(page);
    } finally {
      await ctx.close();
      await adminCtx.close();
    }
  });
});
