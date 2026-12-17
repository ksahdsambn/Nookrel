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

test.describe("T142 Bilingual Agent Deliverable Review in MineView & AgentDispatchPanel", () => {
  test("verifies rev1 delivery -> MineView return preserving doc & feedback -> rev2 resubmit -> MineView approve -> done/completed, bilingual zh-CN/en & 390x844 axe 0 violations", async ({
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
            team_name: "Nookrel T142 Team",
            admin_username: "admin142",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin142", "admin141", "admin140", "admin139", "admin", "admin119"]) {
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

      // 2. Create project, real deliverable doc, and Agent with tasks + docs + REST enabled
      const suf = Date.now().toString().slice(-6);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T142DeliveryProj-${suf}`, description: "T142 delivery review E2E" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      const docTitle = `季度交付报告-${suf}`;
      const docRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: {
          title: docTitle,
          blocks: [
            {
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: "由 Agent 提交的正式业务内容，退回后不应回滚" }],
            },
          ],
        },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(docRes.status());
      const docUid = ((await docRes.json()) as { document: { doc_uid: string } }).document.doc_uid;
      expect(docUid).toBeTruthy();

      const agentRes = await page.request.post(`${BASE}/api/v1/agents/wizard`, {
        data: {
          display_name: `DeliveryBot-${suf}`,
          responsibility: "Deliver verified project reports",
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
          mcp_enabled: false,
          ttl_days: 30,
        },
        headers: adminHeaders,
      });
      expect(agentRes.status(), await agentRes.text()).toBe(201);
      const agentBody = (await agentRes.json()) as {
        agent: { agent_uid: string };
        issued_tokens_once: Array<{ channel: string; raw_token_once: string }>;
      };
      const agentUid = agentBody.agent.agent_uid;
      const agentRestToken = agentBody.issued_tokens_once.find((x) => x.channel === "rest")!
        .raw_token_once;
      const agentHeaders = { Authorization: `Bearer ${agentRestToken}` };

      // 3. Dispatch T1, claim via REST, submit rev1 linking real doc
      const dispatchRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/agent-dispatches`,
        {
          data: {
            agent_uid: agentUid,
            title: `交付验收任务-${suf}`,
            goal: "撰写并提交季度交付报告",
            allowed_resources: [docUid],
            required_categories: ["tasks", "docs"],
            delivery_requirements: "附真实文档链接与变更摘要",
            allow_auto_complete: false,
          },
          headers: adminHeaders,
        },
      );
      expect(dispatchRes.status(), await dispatchRes.text()).toBe(201);
      const taskUid = ((await dispatchRes.json()) as { task_uid: string }).task_uid;

      const claim1Res = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${taskUid}/claim`,
        {
          data: { holder_id: "e2e-delivery-runner", lease_ttl_secs: 60 },
          headers: agentHeaders,
        },
      );
      expect(claim1Res.status(), await claim1Res.text()).toBe(200);
      const lease1 = (await claim1Res.json()) as { lease_token: string; lease_generation: number };

      const deliver1Res = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${taskUid}/deliver`,
        {
          data: {
            lease_token: lease1.lease_token,
            lease_generation: lease1.lease_generation,
            deliverable_links: [{ resource_type: "doc", resource_uid: docUid, label: docTitle }],
            change_summary: "完成首版季度交付报告，请审核",
            self_check_passed: true,
          },
          headers: agentHeaders,
        },
      );
      expect(deliver1Res.status(), await deliver1Res.text()).toBe(200);
      const del1Json = (await deliver1Res.json()) as {
        delivery: { delivery_uid: string; revision_no: number; verification_passed: boolean };
        dispatch: { task_status: string; execution_state: string };
      };
      const del1Uid = del1Json.delivery.delivery_uid;
      expect(del1Json.delivery.revision_no).toBe(1);
      expect(del1Json.delivery.verification_passed).toBe(true);
      expect(del1Json.dispatch.task_status).toBe("in_progress");
      expect(del1Json.dispatch.execution_state).toBe("pending_review");

      // 4. Open /mine ("我自己") -> verify rev1, server-verified badge, deliverable link, axe 0 violations
      await page.goto(`${BASE}/mine`);
      await expect(page.getByTestId("mine-agent-deliveries")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`mine-delivery-${del1Uid}`)).toBeVisible();
      await expect(page.getByTestId(`mine-delivery-verified-${del1Uid}`)).toHaveAttribute(
        "data-verified",
        "true",
      );
      await expect(page.getByTestId(`mine-delivery-link-${del1Uid}-${docUid}`)).toBeVisible();
      await runAxe(page);

      // 5. Return rev1 with feedback from /mine
      const feedbackText = "请补充成本明细与结论";
      await page.getByTestId(`mine-delivery-feedback-${del1Uid}`).fill(feedbackText);
      const returnP = page.waitForResponse(
        (r) =>
          r
            .url()
            .endsWith(
              `/api/v1/projects/${projectUid}/agent-dispatches/${taskUid}/deliveries/${del1Uid}/return`,
            ) && r.request().method() === "POST",
      );
      await page.getByTestId(`mine-delivery-return-${del1Uid}`).click();
      expect((await returnP).status()).toBe(200);
      await expect(page.getByTestId("mine-delivery-notice")).toBeVisible();
      await expect(page.getByTestId(`mine-delivery-${del1Uid}`)).toHaveCount(0);

      // Verify committed document was NOT rolled back!
      const docCheck = await page.request.get(`${BASE}/api/v1/projects/${projectUid}/docs`);
      expect(docCheck.status()).toBe(200);
      expect(await docCheck.text()).toContain(docUid);

      // Verify task stays in_progress and rev1 + feedback preserved in AgentDispatchPanel
      await page.goto(`${BASE}/projects/${projectUid}/tasks`);
      await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-agent-dispatch-btn").click();
      await expect(page.getByTestId(`dispatch-row-${taskUid}`)).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`dispatch-base-status-${taskUid}`)).toHaveAttribute(
        "data-base-status",
        "in_progress",
      );
      await expect(page.getByTestId(`dispatch-exec-status-${taskUid}`)).toHaveAttribute(
        "data-exec-status",
        "waiting_pickup",
      );
      await page.getByTestId(`dispatch-delivery-history-btn-${taskUid}`).click();
      await expect(page.getByTestId(`dispatch-delivery-rev-${del1Uid}`)).toContainText(feedbackText);

      // 6. Agent re-claims T1 via REST and submits rev2 -> approve from /mine!
      const claim2Res = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${taskUid}/claim`,
        {
          data: { holder_id: "e2e-delivery-runner-v2", lease_ttl_secs: 60 },
          headers: agentHeaders,
        },
      );
      expect(claim2Res.status(), await claim2Res.text()).toBe(200);
      const lease2 = (await claim2Res.json()) as { lease_token: string; lease_generation: number };

      const deliver2Res = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${taskUid}/deliver`,
        {
          data: {
            lease_token: lease2.lease_token,
            lease_generation: lease2.lease_generation,
            deliverable_links: [{ resource_type: "doc", resource_uid: docUid, label: docTitle }],
            change_summary: "已补充成本明细与结论（v2）",
            self_check_passed: true,
          },
          headers: agentHeaders,
        },
      );
      expect(deliver2Res.status(), await deliver2Res.text()).toBe(200);
      const del2Uid = ((await deliver2Res.json()) as { delivery: { delivery_uid: string } })
        .delivery.delivery_uid;

      await page.goto(`${BASE}/mine`);
      await expect(page.getByTestId(`mine-delivery-${del2Uid}`)).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`mine-delivery-${del2Uid}`)).toContainText("v2");

      const approveP = page.waitForResponse(
        (r) =>
          r
            .url()
            .endsWith(
              `/api/v1/projects/${projectUid}/agent-dispatches/${taskUid}/deliveries/${del2Uid}/approve`,
            ) && r.request().method() === "POST",
      );
      await page.getByTestId(`mine-delivery-approve-${del2Uid}`).click();
      expect((await approveP).status()).toBe(200);
      await expect(page.getByTestId(`mine-delivery-${del2Uid}`)).toHaveCount(0);

      // 7. Verify English + 390x844 mobile axe 0 violations on /mine and /projects/{puid}/tasks
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("mine-agent-deliveries")).toContainText(
        "Pending Agent Deliverables",
      );
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("mine-agent-deliveries")).toBeVisible();
      await runAxe(page);

      await page.goto(`${BASE}/projects/${projectUid}/tasks`);
      await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-agent-dispatch-btn").click();
      await expect(page.getByTestId(`dispatch-base-status-${taskUid}`)).toHaveAttribute(
        "data-base-status",
        "done",
      );
      await expect(page.getByTestId(`dispatch-exec-status-${taskUid}`)).toHaveAttribute(
        "data-exec-status",
        "completed",
      );
      await page.getByTestId(`dispatch-delivery-history-btn-${taskUid}`).click();
      await expect(page.getByTestId(`dispatch-delivery-rev-${del1Uid}`)).toBeVisible();
      await expect(page.getByTestId(`dispatch-delivery-rev-${del2Uid}`)).toBeVisible();
      await runAxe(page);
    } finally {
      await ctx.close();
    }
  });
});
