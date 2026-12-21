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

test.describe("T141 Bilingual Agent Dispatch Lifecycle (Progress, Sanitization, Approval Pause/Resolve, Reassign, Cancel & A11y)", () => {
  test("verifies progress sanitization, approval-pause approve/reject transitions, reassign cutoff, cancel persistence, zh-CN/en & 390x844 axe 0 violations", async ({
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
            team_name: "Nookrel T141 Team",
            admin_username: "admin141",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin141", "admin140", "admin139", "admin", "admin136", "admin119"]) {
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

      // 2. Create project & two Agents (agentA, agentB) with tasks grant + REST enabled
      const suf = Date.now().toString().slice(-6);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T141LifeProj-${suf}`, description: "T141 lifecycle E2E" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      const agentAName = `AgentAlpha-${suf}`;
      const agentARes = await page.request.post(`${BASE}/api/v1/agents/wizard`, {
        data: {
          display_name: agentAName,
          responsibility: "Primary execution worker",
          owner_user_uid: ownerUid,
          project_grants: [
            {
              project_uid: projectUid,
              role: "editor",
              granted_actions: ["tasks"],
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
      expect(agentARes.status(), await agentARes.text()).toBe(201);
      const agentABody = (await agentARes.json()) as {
        agent: { agent_uid: string };
        issued_tokens_once: Array<{ channel: string; raw_token_once: string }>;
      };
      const agentAUid = agentABody.agent.agent_uid;
      const agentARestToken = agentABody.issued_tokens_once.find((x) => x.channel === "rest")!
        .raw_token_once;

      const agentBName = `AgentBeta-${suf}`;
      const agentBRes = await page.request.post(`${BASE}/api/v1/agents/wizard`, {
        data: {
          display_name: agentBName,
          responsibility: "Backup execution worker",
          owner_user_uid: ownerUid,
          project_grants: [
            {
              project_uid: projectUid,
              role: "editor",
              granted_actions: ["tasks"],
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
      expect(agentBRes.status(), await agentBRes.text()).toBe(201);
      const agentBUid = ((await agentBRes.json()) as { agent: { agent_uid: string } }).agent
        .agent_uid;

      const agentAHeaders = { Authorization: `Bearer ${agentARestToken}` };

      async function dispatchTask(title: string, goal: string): Promise<string> {
        const res = await page.request.post(
          `${BASE}/api/v1/projects/${projectUid}/agent-dispatches`,
          {
            data: {
              agent_uid: agentAUid,
              title,
              goal,
              allowed_resources: [],
              required_categories: ["tasks"],
              delivery_requirements: "Deliver verified update",
            },
            headers: adminHeaders,
          },
        );
        expect(res.status(), await res.text()).toBe(201);
        return ((await res.json()) as { task_uid: string }).task_uid;
      }

      async function claimViaRest(taskUid: string): Promise<{
        lease_token: string;
        lease_generation: number;
      }> {
        const res = await page.request.post(
          `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${taskUid}/claim`,
          {
            data: { holder_id: "e2e-runner-a", lease_ttl_secs: 60 },
            headers: agentAHeaders,
          },
        );
        expect(res.status(), await res.text()).toBe(200);
        return (await res.json()) as { lease_token: string; lease_generation: number };
      }

      // 3. T1: dispatch -> claim -> progress with synthetic secret -> verify 45% + [REDACTED] in UI
      const t1Uid = await dispatchTask(`T141 Progress Task ${suf}`, "Verify progress & approval");
      const t1Lease = await claimViaRest(t1Uid);
      const syntheticSecret = "nka_rest_FAKE1234567890";
      const progRes = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${t1Uid}/progress`,
        {
          data: {
            lease_token: t1Lease.lease_token,
            lease_generation: t1Lease.lease_generation,
            percent: 45,
            summary: `Synced batch with token ${syntheticSecret}`,
            step_name: "sync-batch",
          },
          headers: agentAHeaders,
        },
      );
      expect(progRes.status(), await progRes.text()).toBe(200);

      await page.goto(`${BASE}/projects/${projectUid}/tasks`);
      await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-agent-dispatch-btn").click();
      await expect(page.getByTestId("agent-dispatch-panel")).toBeVisible({ timeout: 15000 });

      await expect(page.getByTestId(`dispatch-progress-${t1Uid}`)).toContainText("45%");
      await expect(page.getByTestId(`dispatch-summary-${t1Uid}`)).toContainText("[REDACTED]");
      expect(await page.content()).not.toContain(syntheticSecret);

      // 4. T1: pause-approval -> reload UI -> verify waiting_approval + in_progress -> Approve Write -> waiting_pickup
      const pause1Res = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${t1Uid}/pause-approval`,
        {
          data: {
            lease_token: t1Lease.lease_token,
            lease_generation: t1Lease.lease_generation,
            approval_uid: "apr_e2e_1",
            summary: "Awaiting human write confirmation",
          },
          headers: agentAHeaders,
        },
      );
      expect(pause1Res.status(), await pause1Res.text()).toBe(200);

      await page.reload();
      await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-agent-dispatch-btn").click();
      await expect(page.getByTestId(`dispatch-row-${t1Uid}`)).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`dispatch-exec-status-${t1Uid}`)).toHaveAttribute(
        "data-exec-status",
        "waiting_approval",
      );
      await expect(page.getByTestId(`dispatch-base-status-${t1Uid}`)).toHaveAttribute(
        "data-base-status",
        "in_progress",
      );
      await expect(page.getByTestId(`dispatch-approval-badge-${t1Uid}`)).toContainText("apr_e2e_1");

      const approveP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches/${t1Uid}/approval-outcome`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`dispatch-approve-write-${t1Uid}`).click();
      expect((await approveP).status()).toBe(200);
      await expect(page.getByTestId(`dispatch-exec-status-${t1Uid}`)).toHaveAttribute(
        "data-exec-status",
        "waiting_pickup",
      );

      // 5. T2: dispatch -> claim -> pause-approval -> Reject Write in UI -> blocked with reason
      const t2Uid = await dispatchTask(`T141 Reject Task ${suf}`, "Verify write rejection");
      const t2Lease = await claimViaRest(t2Uid);
      const pause2Res = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${t2Uid}/pause-approval`,
        {
          data: {
            lease_token: t2Lease.lease_token,
            lease_generation: t2Lease.lease_generation,
            approval_uid: "apr_e2e_2",
            summary: "Requesting high-impact write",
          },
          headers: agentAHeaders,
        },
      );
      expect(pause2Res.status(), await pause2Res.text()).toBe(200);

      await page.getByTestId("dispatch-refresh-btn").click();
      await expect(page.getByTestId(`dispatch-reject-write-${t2Uid}`)).toBeVisible({
        timeout: 10000,
      });
      const rejectP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches/${t2Uid}/approval-outcome`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`dispatch-reject-write-${t2Uid}`).click();
      expect((await rejectP).status()).toBe(200);
      await expect(page.getByTestId(`dispatch-exec-status-${t2Uid}`)).toHaveAttribute(
        "data-exec-status",
        "blocked",
      );
      await expect(page.getByTestId(`dispatch-blocked-reason-${t2Uid}`)).toBeVisible();

      // 6. T3: dispatch -> claim -> reassign to agentB in UI -> verify agentB shown & old agentA progress rejected!
      const t3Uid = await dispatchTask(`T141 Reassign Task ${suf}`, "Verify live reassign cutoff");
      const t3Lease = await claimViaRest(t3Uid);
      await page.getByTestId("dispatch-refresh-btn").click();
      await expect(page.getByTestId(`dispatch-reassign-select-${t3Uid}`)).toBeVisible({
        timeout: 10000,
      });
      await page.getByTestId(`dispatch-reassign-select-${t3Uid}`).selectOption(agentBUid);
      const reassignP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches/${t3Uid}/reassign`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`dispatch-reassign-btn-${t3Uid}`).click();
      expect((await reassignP).status()).toBe(200);
      await expect(page.getByTestId(`dispatch-row-${t3Uid}`)).toContainText(agentBName);

      const staleProgRes = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/tasks/${t3Uid}/progress`,
        {
          data: {
            lease_token: t3Lease.lease_token,
            lease_generation: t3Lease.lease_generation,
            percent: 70,
            summary: "Stale runner write attempt",
            step_name: "stale-step",
          },
          headers: agentAHeaders,
        },
      );
      expect([403, 409]).toContain(staleProgRes.status());

      // 7. T4: dispatch -> cancel in UI -> verify cancelled persists after reload
      const t4Uid = await dispatchTask(`T141 Cancel Task ${suf}`, "Verify cancel persistence");
      await page.getByTestId("dispatch-refresh-btn").click();
      await expect(page.getByTestId(`dispatch-cancel-btn-${t4Uid}`)).toBeVisible({
        timeout: 10000,
      });
      const cancelP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-dispatches/${t4Uid}/cancel`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`dispatch-cancel-btn-${t4Uid}`).click();
      expect((await cancelP).status()).toBe(200);
      await expect(page.getByTestId(`dispatch-exec-status-${t4Uid}`)).toHaveAttribute(
        "data-exec-status",
        "cancelled",
      );

      await page.reload();
      await expect(page.getByTestId("tasks-workspace")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-agent-dispatch-btn").click();
      await expect(page.getByTestId(`dispatch-exec-status-${t4Uid}`)).toHaveAttribute(
        "data-exec-status",
        "cancelled",
      );

      // 8. Bilingual zh-CN -> en + desktop & 390x844 mobile axe-core 0 violations
      await runAxe(page);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("open-agent-dispatch-btn")).toHaveText("Agent Dispatch");
      await expect(page.getByTestId(`dispatch-exec-status-${t4Uid}`)).toContainText("Cancelled");
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("agent-dispatch-panel")).toBeVisible();
      await runAxe(page);
    } finally {
      await ctx.close();
    }
  });
});
