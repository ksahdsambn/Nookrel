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

test.describe("T121 AI Execution Runtime, Readback Verification, Partial Retry, Batch Restore & Browser-Agent Gate", () => {
  test("verifies real browser-Agent write gate, self-approval block, human reject, 2nd-item partial failure -> retry-failed-only, manual-edit-preserving batch restore, Activity attribution, bilingual & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const bobCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const agentCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await adminCtx.newPage();
    const bobPage = await bobCtx.newPage();
    const agentPage = await agentCtx.newPage();

    try {
      // 1. Bootstrap & login admin in zh-CN (always bootstrap "admin" for parallel-spec hermeticity)
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T121 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin121", "admin120", "admin119", "admin118", "admin114"]) {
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
      const adminUid = adminStatus.user?.user_uid ?? "";
      expect(adminUid).toBeTruthy();
      const adminHeaders = { origin, "X-CSRF-Token": adminCsrf };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      const suf = Date.now().toString().slice(-5);

      // 2. Create project, a human editor Bob (to hold edit lease on item 2), a task, and a doc
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T121ExecProj-${suf}`,
          description: "T121 execution runtime & browser-agent gate",
          timezone: "Asia/Shanghai",
        },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = (
        (await projRes.json()) as { project: { project_uid: string } }
      ).project.project_uid;

      const bobUsername = `bob121_${suf}`;
      const bobCreateRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: bobUsername, password: "BobPassword123!" },
        headers: adminHeaders,
      });
      expect(bobCreateRes.status(), await bobCreateRes.text()).toBe(201);
      const bobUid = ((await bobCreateRes.json()) as { user_uid: string }).user_uid;

      const addBobRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
        data: { subject_kind: "human", subject_uid: bobUid, role: "editor" },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(addBobRes.status());

      const bobLoginRes = await bobPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: bobUsername, password: "BobPassword123!" },
        headers: { origin },
      });
      expect(bobLoginRes.status(), await bobLoginRes.text()).toBe(200);
      const bobCsrf = ((await bobLoginRes.json()) as { csrf_token: string }).csrf_token;
      const bobHeaders = { origin, "X-CSRF-Token": bobCsrf };

      // Create Task 1 and Doc 2
      const task1Res = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tasks`, {
        data: { title: "任务一-原始标题", assignee_uid: adminUid },
        headers: adminHeaders,
      });
      expect(task1Res.status(), await task1Res.text()).toBe(201);
      const task1 = (await task1Res.json()) as { task_uid: string; version: number; title: string };

      const doc2Res = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: { title: "文档二-原始标题" },
        headers: adminHeaders,
      });
      expect(doc2Res.status(), await doc2Res.text()).toBe(201);
      const doc2Json = (await doc2Res.json()) as {
        document: { doc_uid: string; current_version: number; title: string };
      };
      const doc2 = doc2Json.document;

      // 3. Provision a REAL Browser Agent (account_kind='agent') via HTTP & log in on isolated BrowserContext
      const agentDisplay = `BrowserBot-${suf}`;
      const createAgentRes = await page.request.post(`${BASE}/api/v1/agents`, {
        data: {
          display_name: agentDisplay,
          responsibility: "Browser Agent E2E execution",
          owner_user_uid: adminUid,
          rest_enabled: false,
          mcp_enabled: false,
        },
        headers: adminHeaders,
      });
      expect(createAgentRes.status(), await createAgentRes.text()).toBe(201);
      const agentUid = ((await createAgentRes.json()) as { agent_uid: string }).agent_uid;
      expect(agentUid).toMatch(/^agt[_-]/);

      const agentUsername = `agt121_${suf}`;
      const webLoginRes = await page.request.post(
        `${BASE}/api/v1/agents/${agentUid}/web-login`,
        {
          data: {
            enabled: true,
            username: agentUsername,
            password: "AgentPassword123!",
          },
          headers: adminHeaders,
        },
      );
      expect(webLoginRes.status(), await webLoginRes.text()).toBe(200);

      const addAgentRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/members`,
        {
          data: {
            subject_kind: "agent",
            subject_uid: agentUid,
            role: "agent",
            granted_actions: "read,edit_content",
          },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(addAgentRes.status());

      const agentLoginRes = await agentPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: agentUsername, password: "AgentPassword123!" },
        headers: { origin },
      });
      expect(agentLoginRes.status(), await agentLoginRes.text()).toBe(200);
      const agentLoginJson = (await agentLoginRes.json()) as {
        csrf_token: string;
        user: { account_kind: string };
      };
      expect(agentLoginJson.user.account_kind).toBe("agent");
      const agentHeaders = { origin, "X-CSRF-Token": agentLoginJson.csrf_token };

      // 4. Direct unapproved write by Browser Agent -> blocked 403 AGENT_APPROVAL_REQUIRED, task untouched
      const directWriteRes = await agentPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tasks/${task1.task_uid}`,
        {
          data: { title: "未经审批直接修改", expected_version: task1.version },
          headers: agentHeaders,
        },
      );
      expect(directWriteRes.status(), await directWriteRes.text()).toBe(403);
      const directWriteErr = (await directWriteRes.json()) as { code: string };
      expect(directWriteErr.code).toBe("AGENT_APPROVAL_REQUIRED");

      const task1AfterDirect = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/${task1.task_uid}`)
      ).json()) as { title: string; version: number };
      expect(task1AfterDirect.title).toBe("任务一-原始标题");
      expect(task1AfterDirect.version).toBe(task1.version);

      // 5. Browser Agent proposes Plan 1 -> submits -> attempts self-approve (403) -> Human rejects -> zero writes
      const rejPlanRes = await agentPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans`,
        {
          data: {
            title: `Agent待拒计划-${suf}`,
            channel: "browser_agent",
            executor_uid: agentUid,
            scope: { project_uid: projectUid, resource_kinds: ["task"] },
            expires_in_secs: 3600,
            items: [
              {
                item_key: `pit-rej-${suf}`,
                resource_kind: "task",
                resource_uid: task1.task_uid,
                action_kind: "update",
                risk_level: "low",
                depends_on_keys: [],
                before: { title: "任务一-原始标题" },
                after: { title: "被拒绝的标题" },
              },
            ],
          },
          headers: agentHeaders,
        },
      );
      expect([200, 201]).toContain(rejPlanRes.status());
      const rejPlanUid = (
        (await rejPlanRes.json()) as { plan: { plan_uid: string } }
      ).plan.plan_uid;

      const rejSubmitRes = await agentPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans/${rejPlanUid}/submit-for-approval`,
        { data: {}, headers: agentHeaders },
      );
      expect(rejSubmitRes.status(), await rejSubmitRes.text()).toBe(200);
      const rejApprovalUid = (
        (await rejSubmitRes.json()) as { approval: { approval_uid: string } }
      ).approval.approval_uid;

      // Agent self-approval MUST fail 403 AGENT_SELF_APPROVAL_FORBIDDEN
      const selfApproveRes = await agentPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/approvals/${rejApprovalUid}/approve`,
        { data: {}, headers: agentHeaders },
      );
      expect(selfApproveRes.status(), await selfApproveRes.text()).toBe(403);
      expect(((await selfApproveRes.json()) as { code: string }).code).toBe(
        "AGENT_SELF_APPROVAL_FORBIDDEN",
      );

      // Human rejects -> zero task mutation
      const humanRejectRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/approvals/${rejApprovalUid}/reject`,
        { data: { reason: "不需要此次修改" }, headers: adminHeaders },
      );
      expect(humanRejectRes.status(), await humanRejectRes.text()).toBe(200);
      const task1AfterRej = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/${task1.task_uid}`)
      ).json()) as { title: string; version: number };
      expect(task1AfterRej.title).toBe("任务一-原始标题");

      // 6. Browser Agent proposes 2-item batch plan (Task 1 + Doc 2) -> Human approves in Drawer
      const execPlanRes = await agentPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans`,
        {
          data: {
            title: `Agent双项执行计划-${suf}`,
            channel: "browser_agent",
            executor_uid: agentUid,
            scope: { project_uid: projectUid, resource_kinds: ["task", "doc"] },
            expires_in_secs: 3600,
            items: [
              {
                item_key: `pit-exec-1-${suf}`,
                resource_kind: "task",
                resource_uid: task1.task_uid,
                action_kind: "update",
                risk_level: "low",
                depends_on_keys: [],
                before: { title: "任务一-原始标题" },
                after: { title: "Agent批量更新-任务一" },
              },
              {
                item_key: `pit-exec-2-${suf}`,
                resource_kind: "doc",
                resource_uid: doc2.doc_uid,
                action_kind: "update",
                risk_level: "low",
                depends_on_keys: [],
                before: { title: "文档二-原始标题" },
                after: { title: "Agent批量更新-文档二" },
              },
            ],
          },
          headers: agentHeaders,
        },
      );
      expect([200, 201]).toContain(execPlanRes.status());
      const execPlanUid = (
        (await execPlanRes.json()) as { plan: { plan_uid: string } }
      ).plan.plan_uid;

      const execSubmitRes = await agentPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans/${execPlanUid}/submit-for-approval`,
        { data: {}, headers: agentHeaders },
      );
      expect(execSubmitRes.status(), await execSubmitRes.text()).toBe(200);

      // Human opens Change Plan Drawer, approves the Browser Agent's plan
      await page.goto(`${BASE}/projects/${projectUid}?plan=${encodeURIComponent(execPlanUid)}`);
      await expect(page.getByTestId("ai-change-plan-drawer")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("plan-approve-btn")).toBeVisible({ timeout: 10000 });

      const approveExecP = page.waitForResponse(
        (r) => r.url().endsWith("/approve") && r.request().method() === "POST",
      );
      await page.getByTestId("plan-approve-btn").click();
      expect((await approveExecP).status()).toBe(200);
      await expect(page.getByTestId("plan-execute-btn")).toBeVisible({ timeout: 10000 });

      // 7. Bob acquires edit lease on Doc 2 right before execution -> forces 2nd-item partial failure!
      const bobLeaseRes = await bobPage.request.post(
        `${BASE}/api/v1/docs/${doc2.doc_uid}/lease/acquire`,
        { data: { ttl_ms: 60000 }, headers: bobHeaders },
      );
      expect(bobLeaseRes.status(), await bobLeaseRes.text()).toBe(200);
      const bobLeaseToken = (
        (await bobLeaseRes.json()) as { lease: { lease_token: string } }
      ).lease.lease_token;

      const execRunP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/runs") && r.request().method() === "POST",
      );
      await page.getByTestId("plan-execute-btn").click();
      const execRunResp = await execRunP;
      expect([200, 201]).toContain(execRunResp.status());
      const execRunJson = (await execRunResp.json()) as {
        run: {
          run_uid: string;
          status: string;
          steps: Array<{ step_uid: string; seq_no: number; status: string; attempt_count: number }>;
        };
      };
      const runUid = execRunJson.run.run_uid;
      const step1Uid = execRunJson.run.steps.find((s) => s.seq_no === 1)!.step_uid;
      const step2Uid = execRunJson.run.steps.find((s) => s.seq_no === 2)!.step_uid;

      const runDrawer = page.getByTestId("ai-run-status-drawer");
      await expect(runDrawer).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("run-status-pill")).toHaveAttribute(
        "data-run-status",
        "partial_failed",
      );
      await expect(page.getByTestId(`run-step-status-${step1Uid}`)).toHaveAttribute(
        "data-step-status",
        "succeeded",
      );
      await expect(page.getByTestId(`run-step-readback-${step1Uid}`)).toHaveAttribute(
        "data-readback",
        "verified",
      );
      await expect(page.getByTestId(`run-step-attempts-${step1Uid}`)).toHaveText("1");
      await expect(page.getByTestId(`run-step-status-${step2Uid}`)).toHaveAttribute(
        "data-step-status",
        "failed",
      );
      await expect(page.getByTestId("run-retry-btn")).toBeVisible();
      await runAxe(page);

      // Capture Task 1 version after initial partial execution (must NOT change during retry!)
      const task1AfterPartial = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/${task1.task_uid}`)
      ).json()) as { title: string; version: number };
      expect(task1AfterPartial.title).toBe("Agent批量更新-任务一");
      const versionAfterStep1 = task1AfterPartial.version;

      // 8. Bob releases Doc 2 lease -> Human clicks "仅重试失败项" -> ONLY step 2 retries!
      const bobReleaseRes = await bobPage.request.post(
        `${BASE}/api/v1/docs/${doc2.doc_uid}/lease/release`,
        { data: { lease_token: bobLeaseToken }, headers: bobHeaders },
      );
      expect(bobReleaseRes.status(), await bobReleaseRes.text()).toBe(200);

      const retryP = page.waitForResponse(
        (r) => r.url().endsWith(`/ai/runs/${runUid}/retry`) && r.request().method() === "POST",
      );
      await page.getByTestId("run-retry-btn").click();
      expect((await retryP).status()).toBe(200);

      await expect(page.getByTestId("run-status-pill")).toHaveAttribute(
        "data-run-status",
        "succeeded",
      );
      await expect(page.getByTestId(`run-step-attempts-${step1Uid}`)).toHaveText("1");
      await expect(page.getByTestId(`run-step-status-${step2Uid}`)).toHaveAttribute(
        "data-step-status",
        "succeeded",
      );
      await expect(page.getByTestId(`run-step-readback-${step2Uid}`)).toHaveAttribute(
        "data-readback",
        "verified",
      );

      // Verify Task 1 version stayed untouched & Doc 2 now updated
      const task1AfterRetry = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/${task1.task_uid}`)
      ).json()) as { version: number };
      expect(task1AfterRetry.version).toBe(versionAfterStep1);

      const doc2AfterRetry = (
        (await (await page.request.get(`${BASE}/api/v1/docs/${doc2.doc_uid}`)).json()) as {
          document: { title: string };
        }
      ).document;
      expect(doc2AfterRetry.title).toBe("Agent批量更新-文档二");

      // 9. Human manually edits Task 1 -> Clicks "按批次恢复" -> Doc 2 reverted, Task 1 manual edit preserved!
      const manualEditRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tasks/${task1.task_uid}`,
        {
          data: { title: "人工后续修改标题", expected_version: versionAfterStep1 },
          headers: adminHeaders,
        },
      );
      expect(manualEditRes.status(), await manualEditRes.text()).toBe(200);

      const restoreP = page.waitForResponse(
        (r) => r.url().endsWith(`/ai/runs/${runUid}/restore`) && r.request().method() === "POST",
      );
      await page.getByTestId("run-restore-btn").click();
      expect((await restoreP).status()).toBe(200);

      await expect(page.getByTestId("run-status-pill")).toHaveAttribute(
        "data-run-status",
        "restored",
      );
      await expect(page.getByTestId("run-restore-conflicts")).toBeVisible();
      await expect(page.getByTestId("run-restore-conflicts")).toContainText(task1.task_uid);

      // Verify Task 1 manual edit was NOT overwritten and Doc 2 reverted to original title
      const task1AfterRestore = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/${task1.task_uid}`)
      ).json()) as { title: string };
      expect(task1AfterRestore.title).toBe("人工后续修改标题");

      const doc2AfterRestore = (
        (await (await page.request.get(`${BASE}/api/v1/docs/${doc2.doc_uid}`)).json()) as {
          document: { title: string };
        }
      ).document;
      expect(doc2AfterRestore.title).toBe("文档二-原始标题");

      // 10. Verify Activity feed attributes Browser Agent independent identity & opens Run Drawer
      await page.goto(`${BASE}/activity`);
      const activityList = page.getByTestId("activity-list");
      await expect(activityList).toBeVisible({ timeout: 15000 });
      await expect(activityList).toContainText("agent/browser_agent");
      await expect(page.getByTestId(`activity-open-run-${runUid}`)).toBeVisible();
      await page.getByTestId(`activity-open-run-${runUid}`).click();
      await expect(runDrawer).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("run-meta-uid")).toContainText(runUid);

      // 11. Switch zh-CN -> en, verify bilingual labels + narrow screen (390x844) + axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(runDrawer).toContainText("AI Execution Status & Batch Recovery");
      await expect(page.getByTestId("run-status-pill")).toHaveText("Restored");
      await expect(page.getByTestId("run-restore-conflicts")).toContainText(
        "Batch Restore Preserved Subsequent Manual Edits",
      );
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(runDrawer).toBeVisible();
      await runAxe(page);
    } finally {
      await agentCtx.close();
      await bobCtx.close();
      await adminCtx.close();
    }
  });
});
