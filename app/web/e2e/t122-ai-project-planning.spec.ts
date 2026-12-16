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

test.describe("T122 Built-in AI Project Planning, Partial Cancel, Idempotent Commit, Minutes-to-Tasks & Bilingual a11y", () => {
  test("verifies can_create_project guard, NL preview (zero writes), partial task cancel, idempotent commit (zero duplicates), doc-to-tasks preview, bilingual zh-CN/en & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const memberCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await adminCtx.newPage();
    const memberPage = await memberCtx.newPage();

    try {
      // 1. Bootstrap & login admin in zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T122 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin122", "admin121", "admin120", "admin119"]) {
        const res = await page.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (res.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
        user?: { user_uid: string };
      };
      const adminCsrf = String(adminStatus.csrf_token ?? "");
      const adminHeaders = { origin, "X-CSRF-Token": adminCsrf };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      const suf = Date.now().toString().slice(-5);

      // 2. Create normal member WITHOUT can_create_project -> blocked 403 PROJECT_CREATE_FORBIDDEN
      const restrictedUsername = `nocreate122_${suf}`;
      const createMemRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: {
          username: restrictedUsername,
          password: "MemberPassword123!",
          can_create_project: false,
        },
        headers: adminHeaders,
      });
      expect(createMemRes.status(), await createMemRes.text()).toBe(201);

      const memLoginRes = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: restrictedUsername, password: "MemberPassword123!" },
        headers: { origin },
      });
      expect(memLoginRes.status(), await memLoginRes.text()).toBe(200);
      const memCsrf = ((await memLoginRes.json()) as { csrf_token: string }).csrf_token;
      const memHeaders = { origin, "X-CSRF-Token": memCsrf };

      const forbiddenPreviewRes = await memberPage.request.post(
        `${BASE}/api/v1/ai/project-plans/preview`,
        {
          data: { prompt: "创建一个未授权项目" },
          headers: memHeaders,
        },
      );
      expect(forbiddenPreviewRes.status(), await forbiddenPreviewRes.text()).toBe(403);
      expect(((await forbiddenPreviewRes.json()) as { code: string }).code).toBe(
        "PROJECT_CREATE_FORBIDDEN",
      );

      // 3. Admin opens /projects -> opens lazy "AI 规划项目" modal
      await page.goto(`${BASE}/projects`);
      await expect(page.getByTestId("open-ai-planner-btn")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-ai-planner-btn").click();

      const modal = page.getByTestId("ai-project-planner-modal");
      await expect(modal).toBeVisible({ timeout: 15000 });
      await expect(modal).toContainText("AI 规划项目");
      await runAxe(page);

      const plannedName = `T122AiPlanned-${suf}`;
      await page
        .getByTestId("ai-planner-prompt")
        .fill("为 2026 Q2 客户交付搭建项目，拆解需求确认、联调测试、上线验收三项任务");
      await page.getByTestId("ai-planner-name").fill(plannedName);

      const previewP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/project-plans/preview") && r.request().method() === "POST",
      );
      await page.getByTestId("ai-planner-preview-btn").click();
      const previewResp = await previewP;
      expect([200, 201]).toContain(previewResp.status());
      const previewJson = (await previewResp.json()) as {
        project_plan: {
          project_plan_uid: string;
          idempotency_key: string;
          tasks_draft: Array<{ item_key: string; title: string; selected: boolean }>;
        };
      };
      const projectPlanUid = previewJson.project_plan.project_plan_uid;
      const idemKey = previewJson.project_plan.idempotency_key;
      expect(previewJson.project_plan.tasks_draft.length).toBeGreaterThanOrEqual(2);

      // Assert zero project created during preview
      const projectsBeforeRes = await page.request.get(`${BASE}/api/v1/projects`);
      const projectsBefore = (
        (await projectsBeforeRes.json()) as { projects: Array<{ name: string }> }
      ).projects;
      expect(projectsBefore.some((p) => p.name === plannedName)).toBe(false);

      await expect(page.getByTestId("ai-planner-preview")).toBeVisible();
      await expect(page.getByTestId("ai-planner-draft-name")).toContainText(plannedName);
      await expect(page.getByTestId("ai-planner-tasks-table")).toBeVisible();

      // 4. Cancel the last task item in preview before commit
      const canceledTask =
        previewJson.project_plan.tasks_draft[previewJson.project_plan.tasks_draft.length - 1]!;
      const keptTask = previewJson.project_plan.tasks_draft[0]!;

      const toggleP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/project-plans/${projectPlanUid}/items`) &&
          r.request().method() === "PATCH",
      );
      await page.getByTestId(`ai-planner-toggle-${canceledTask.item_key}`).click();
      expect((await toggleP).status()).toBe(200);
      await expect(page.getByTestId(`ai-planner-toggle-${canceledTask.item_key}`)).not.toBeChecked();
      await runAxe(page);

      // 5. Confirm & commit project plan
      const commitP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/project-plans/${projectPlanUid}/commit`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("ai-planner-commit-btn").click();
      const commitResp = await commitP;
      expect(commitResp.status()).toBe(200);
      const commitJson = (await commitResp.json()) as {
        project_uid: string;
        project_plan: { created_project_uid: string };
      };
      const createdProjectUid =
        commitJson.project_uid || commitJson.project_plan.created_project_uid;
      expect(createdProjectUid).toMatch(/^prj-/);

      // Idempotent duplicate commit with same Idempotency-Key returns SAME project_uid and creates zero duplicates!
      const replayRes = await page.request.post(
        `${BASE}/api/v1/ai/project-plans/${projectPlanUid}/commit`,
        {
          data: { confirmed: true, idempotency_key: idemKey },
          headers: { ...adminHeaders, "Idempotency-Key": idemKey },
        },
      );
      expect(replayRes.status(), await replayRes.text()).toBe(200);
      const replayJson = (await replayRes.json()) as { project_uid: string };
      expect(replayJson.project_uid).toBe(createdProjectUid);

      const projectsAfter = (
        (await (await page.request.get(`${BASE}/api/v1/projects`)).json()) as {
          projects: Array<{ project_uid: string; name: string }>;
        }
      ).projects;
      expect(projectsAfter.filter((p) => p.name === plannedName)).toHaveLength(1);

      // Verify only kept tasks were created and canceled task was excluded
      const wsRes = await page.request.get(
        `${BASE}/api/v1/projects/${createdProjectUid}/tasks/workspace`,
      );
      expect(wsRes.status(), await wsRes.text()).toBe(200);
      const wsJson = (await wsRes.json()) as { tasks: Array<{ title: string }> };
      expect(wsJson.tasks.some((t) => t.title === keptTask.title)).toBe(true);
      expect(wsJson.tasks.some((t) => t.title === canceledTask.title)).toBe(false);

      // Click Open Created Project button
      await page.getByTestId("ai-planner-open-project-btn").click();
      await expect(page).toHaveURL(new RegExp(`/projects/${createdProjectUid}`));

      // 6. Doc / Meeting Minutes -> Tasks preview button in DocsWorkspace
      const minutesDocRes = await page.request.post(
        `${BASE}/api/v1/projects/${createdProjectUid}/docs`,
        {
          data: {
            title: `项目启动会纪要-${suf}`,
            blocks: [
              {
                block_uid: `blk-m1-${suf}`,
                block_type: "paragraph",
                content: { text: "TODO: 整理客户验收清单" },
              },
              {
                block_uid: `blk-m2-${suf}`,
                block_type: "paragraph",
                content: { text: "TODO: 安排上线培训会议" },
              },
            ],
          },
          headers: adminHeaders,
        },
      );
      expect(minutesDocRes.status(), await minutesDocRes.text()).toBe(201);
      const minutesDocUid = (
        (await minutesDocRes.json()) as { document: { doc_uid: string } }
      ).document.doc_uid;

      await page.goto(`${BASE}/projects/${createdProjectUid}/docs`);
      await expect(page.getByTestId(`open-doc-${minutesDocUid}`)).toBeVisible({ timeout: 15000 });
      await page.getByTestId(`open-doc-${minutesDocUid}`).click();
      await expect(page.getByTestId("doc-to-tasks-btn")).toBeVisible({ timeout: 15000 });

      const docToTasksP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/docs/${minutesDocUid}/to-tasks/preview`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("doc-to-tasks-btn").click();
      expect([200, 201]).toContain((await docToTasksP).status());

      await expect(page.getByTestId("ai-change-plan-drawer")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("plan-items-list")).toContainText("整理客户验收清单");
      await runAxe(page);

      // 7. Switch zh-CN -> en, verify planner & drawer translate cleanly, narrow screen (390x844), axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(page.getByTestId("ai-change-plan-drawer")).toContainText("Change Plan Preview");
      await runAxe(page);

      await page.goto(`${BASE}/projects`);
      await expect(page.getByTestId("open-ai-planner-btn")).toHaveText("AI Project Planner");
      await page.getByTestId("open-ai-planner-btn").click();
      await expect(modal).toContainText("AI Project Planner (Preview Before Commit)");
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(modal).toBeVisible();
      await runAxe(page);
    } finally {
      await memberCtx.close();
      await adminCtx.close();
    }
  });
});
