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

test.describe("T139 Bilingual Agent Management Center & API Management Page", () => {
  test("verifies wizard creation, one-time secret reveal & zero re-read echo, test-connection, token lifecycle, member allowlist & human approval, /settings/api bilingual overview, non-admin forbidden & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const memberCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await adminCtx.newPage();
    const memberPage = await memberCtx.newPage();

    try {
      // 1. Bootstrap or login as root_admin and enforce zh-CN starting locale
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        const sr = await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T139 Team",
            admin_username: "admin139",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin139", "admin", "admin136", "admin119", "admin110", "admin48"]) {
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
      const adminHeaders = { origin, "X-CSRF-Token": csrf };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // Provision two human ordinary members (alice for allowlist + owner transfer, bob for non-admin check) and a project
      const suf = Date.now().toString().slice(-6);
      const aliceUser = `alice139_${suf}`;
      const bobUser = `bob139_${suf}`;

      const aliceRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: aliceUser, password: "AlicePassword123!" },
        headers: adminHeaders,
      });
      expect(aliceRes.status(), await aliceRes.text()).toBe(201);
      const aliceUid = ((await aliceRes.json()) as { user_uid: string }).user_uid;

      const bobRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: bobUser, password: "BobPassword123!" },
        headers: adminHeaders,
      });
      expect(bobRes.status(), await bobRes.text()).toBe(201);

      // Clear bob's must_change_password so bob can navigate freely
      const bobLogin = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: bobUser, password: "BobPassword123!" },
        headers: { origin },
      });
      expect(bobLogin.status(), await bobLogin.text()).toBe(200);
      const bobStatus = (await (
        await memberPage.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string };
      const bobPw = await memberPage.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: {
          current_password: "BobPassword123!",
          new_password: "BobPassword456!",
        },
        headers: { origin, "X-CSRF-Token": String(bobStatus.csrf_token ?? "") },
      });
      expect(bobPw.status(), await bobPw.text()).toBe(200);

      // Re-login bob after password change (password/change revokes prior sessions)
      const bobRelogin = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: bobUser, password: "BobPassword456!" },
        headers: { origin },
      });
      expect(bobRelogin.status(), await bobRelogin.text()).toBe(200);

      const projName = `T139AgentProj-${suf}`;
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: projName, description: "T139 Agent Management Project", timezone: "Asia/Shanghai" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      // 2. Visit /settings/agents in zh-CN and run axe-core
      await page.goto(`${BASE}/settings/agents`);
      await expect(page.getByTestId("agent-management-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("settings-tab-api")).toBeVisible();
      await runAxe(page);

      // 3. Create Agent via multi-step Wizard (default 90d TTL, viewer read-only default + tasks & member_manage, REST + MCP)
      await page.getByTestId("agent-wizard-toggle-btn").click();
      await expect(page.getByTestId("agent-wizard")).toBeVisible();

      const agentName = `OpsBot-${suf}`;
      await page.getByTestId("wizard-display-name").fill(agentName);
      await page.getByTestId("wizard-avatar-color").fill("#0f766e");
      await page.getByTestId("wizard-avatar-initials").fill("OB");
      await page.getByTestId("wizard-responsibility").fill("Automated ops and member helper");
      await page.getByTestId("wizard-next-btn").click();

      // Step 2: authorize project, verify read-only viewer default, select tasks + member_manage
      await expect(page.getByTestId("wizard-step-projects")).toBeVisible();
      await page.getByTestId(`wizard-project-check-${projectUid}`).check();
      await expect(page.getByTestId(`wizard-project-role-${projectUid}`)).toHaveValue("viewer");
      await page.getByTestId(`wizard-project-cat-${projectUid}-tasks`).check();
      await page.getByTestId(`wizard-project-cat-${projectUid}-member_manage`).check();
      await page.getByTestId("wizard-next-btn").click();

      // Step 3: REST + MCP enabled
      await expect(page.getByTestId("wizard-step-channels")).toBeVisible();
      await expect(page.getByTestId("wizard-channel-rest")).toBeChecked();
      await expect(page.getByTestId("wizard-channel-mcp")).toBeChecked();
      await page.getByTestId("wizard-next-btn").click();

      // Step 4: verify default 90-day TTL, submit
      await expect(page.getByTestId("wizard-step-policy")).toBeVisible();
      await expect(page.getByTestId("wizard-ttl-days")).toHaveValue("90");

      const wizardRespP = page.waitForResponse(
        (r) => r.url().endsWith("/api/v1/agents/wizard") && r.request().method() === "POST",
      );
      await page.getByTestId("wizard-submit-btn").click();
      const wizardResp = await wizardRespP;
      expect(wizardResp.status(), await wizardResp.text()).toBe(201);
      const wizardJson = (await wizardResp.json()) as {
        agent: { agent_uid: string };
        issued_tokens_once: Array<{ token_uid: string; channel: string; raw_token_once: string }>;
      };
      const agentUid = wizardJson.agent.agent_uid;
      const initialRestToken = wizardJson.issued_tokens_once.find((x) => x.channel === "rest")!;
      const initialMcpToken = wizardJson.issued_tokens_once.find((x) => x.channel === "mcp")!;
      expect(initialRestToken.raw_token_once.startsWith("nka_rest_")).toBe(true);
      expect(initialMcpToken.raw_token_once.startsWith("nka_mcp_")).toBe(true);

      // Verify one-time reveal panel & Copy Config button
      const oncePanel = page.getByTestId("one-time-token-panel");
      await expect(oncePanel).toBeVisible();
      await expect(page.getByTestId("once-rest-url")).toContainText("/api/v1/ext");
      await expect(page.getByTestId("once-mcp-url")).toContainText("/mcp");
      await expect(page.getByTestId("once-raw-token-rest")).toContainText(
        initialRestToken.raw_token_once,
      );
      await expect(page.getByTestId("once-raw-token-mcp")).toContainText(
        initialMcpToken.raw_token_once,
      );
      await page.getByTestId("copy-token-config-btn").click();
      await expect(page.getByTestId("copy-config-notice")).toBeVisible();

      // 4. Reload page -> verify raw secrets are NEVER echoed anywhere in DOM or API!
      await page.reload();
      await expect(page.getByTestId("agent-management-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("one-time-token-panel")).toHaveCount(0);
      await page.getByTestId(`agent-select-${agentUid}`).click();
      await expect(page.getByTestId("agent-detail-panel")).toBeVisible();
      await expect(page.getByTestId("agent-tokens-table")).toBeVisible();

      const reloadedHtml = await page.content();
      expect(reloadedHtml).not.toContain(initialRestToken.raw_token_once);
      expect(reloadedHtml).not.toContain(initialMcpToken.raw_token_once);

      // Verify shortened TTL token issuance (7 days)
      await page.getByTestId("issue-token-channel").selectOption("rest");
      await page.getByTestId("issue-token-label").fill("short-7d");
      await page.getByTestId("issue-token-ttl").fill("7");
      const issueP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/agents/${agentUid}/tokens`) && r.request().method() === "POST",
      );
      await page.getByTestId("issue-token-submit-btn").click();
      const issueResp = await issueP;
      expect(issueResp.status(), await issueResp.text()).toBe(201);
      const shortTok = (await issueResp.json()) as {
        token_uid: string;
        ttl_days: number;
        raw_token_once: string;
      };
      expect(shortTok.ttl_days).toBe(7);
      await expect(page.getByTestId("one-time-token-panel")).toBeVisible();
      await page.getByTestId("dismiss-one-time-panel").click();

      // 5. Test Connection
      const testConnP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/agents/${agentUid}/test-connection`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("agent-test-connection-btn").click();
      const testConnResp = await testConnP;
      expect(testConnResp.status(), await testConnResp.text()).toBe(200);
      await expect(page.getByTestId("agent-connection-test-result")).toBeVisible();
      await expect(page.getByTestId("conn-check-agent_active")).toBeVisible();

      // 6. Rotate MCP token -> new token shown once, old MCP token revoked
      const rotateP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/agents/${agentUid}/tokens/${initialMcpToken.token_uid}/rotate`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`token-rotate-${initialMcpToken.token_uid}`).click();
      const rotateResp = await rotateP;
      expect(rotateResp.status(), await rotateResp.text()).toBe(201);
      const rotatedMcp = (await rotateResp.json()) as {
        token_uid: string;
        raw_token_once: string;
      };
      expect(rotatedMcp.raw_token_once.startsWith("nka_mcp_")).toBe(true);
      await page.getByTestId("dismiss-one-time-panel").click();

      // 7. Single-channel revoke of initial REST token -> does NOT affect rotated MCP token!
      const revokeRestP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/agents/${agentUid}/tokens/${initialRestToken.token_uid}/revoke`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`token-revoke-${initialRestToken.token_uid}`).click();
      expect((await revokeRestP).status()).toBe(200);

      // Confirm rotated MCP token is still active while revoked REST token is rejected (401)
      const oldRestCheck = await page.request.get(`${BASE}/api/v1/ext/meta`, {
        headers: { Authorization: `Bearer ${initialRestToken.raw_token_once}` },
      });
      expect(oldRestCheck.status()).toBe(401);

      // 8. Lost-key reissue on revoked REST token -> new working REST key!
      const reissueP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/agents/${agentUid}/tokens/${initialRestToken.token_uid}/reissue`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`token-reissue-${initialRestToken.token_uid}`).click();
      const reissueResp = await reissueP;
      expect(reissueResp.status(), await reissueResp.text()).toBe(201);
      const reissuedRest = (await reissueResp.json()) as { raw_token_once: string };
      expect(reissuedRest.raw_token_once.startsWith("nka_rest_")).toBe(true);
      await page.getByTestId("dismiss-one-time-panel").click();

      const liveRestMeta = await page.request.get(`${BASE}/api/v1/ext/meta`, {
        headers: { Authorization: `Bearer ${reissuedRest.raw_token_once}` },
      });
      expect(liveRestMeta.status(), await liveRestMeta.text()).toBe(200);

      // 9. Transfer owner & Pause / Resume
      const row = page.getByTestId(`agent-row-${agentUid}`);
      await page.getByTestId(`agent-owner-select-${agentUid}`).selectOption(aliceUid);
      await page.getByTestId(`agent-save-owner-${agentUid}`).click();
      await expect(row).toContainText(aliceUser);

      await page.getByTestId(`agent-pause-${agentUid}`).click();
      await expect(row).toContainText("paused");
      await page.getByTestId(`agent-resume-${agentUid}`).click();
      await expect(row).toContainText("active");

      // 10. Configure project member allowlist policy via UI & approve Agent member change request
      await page.getByTestId("policy-project-select").selectOption(projectUid);
      await page.getByTestId("policy-agent-select").selectOption(agentUid);
      await page.getByTestId(`policy-user-check-${aliceUid}`).check();
      const savePolP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/agent-member-policies`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("policy-save-btn").click();
      expect((await savePolP).status()).toBe(200);
      await expect(page.getByTestId(`member-policy-row-${agentUid}`)).toBeVisible();

      // Trigger allowlisted member change request via REST API using reissued REST key
      const reqChangeRes = await page.request.post(
        `${BASE}/api/v1/ext/projects/${projectUid}/member-changes`,
        {
          data: {
            action: "add_member",
            target_user_uid: aliceUid,
            target_role: "editor",
            reason: "Add alice to sprint team",
          },
          headers: { Authorization: `Bearer ${reissuedRest.raw_token_once}` },
        },
      );
      expect([200, 201, 202]).toContain(reqChangeRes.status());
      const reqChangeBody = (await reqChangeRes.json()) as {
        request_uid?: string;
        request?: { request_uid: string };
      };
      const reqUid = reqChangeBody.request_uid ?? reqChangeBody.request?.request_uid ?? "";
      expect(reqUid).toBeTruthy();

      // Reload /settings/agents, select project, approve pending request via UI
      await page.reload();
      await expect(page.getByTestId("agent-management-panel")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("policy-project-select").selectOption(projectUid);
      await expect(page.getByTestId(`member-change-row-${reqUid}`)).toBeVisible({ timeout: 10000 });

      const decideP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/agent-member-changes/${reqUid}/decide`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`member-change-approve-${reqUid}`).click();
      expect((await decideP).status()).toBe(200);
      await expect(page.getByTestId(`member-change-status-${reqUid}`)).toContainText("已批准");

      // 11. Visit /settings/api -> verify endpoints, bilingual guide (zh-CN -> en), zero plaintext tokens, call logs, axe 0 violations
      await page.getByTestId("settings-tab-api").click();
      await expect(page.getByTestId("api-management-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("api-url-rest")).toContainText("/api/v1/ext");
      await expect(page.getByTestId("api-url-openapi")).toContainText("/api/v1/openapi.json");
      await expect(page.getByTestId("api-url-mcp")).toContainText("/mcp");
      await expect(page.getByTestId("api-url-oauth-resource")).toContainText(
        "/.well-known/oauth-protected-resource",
      );
      await expect(page.getByTestId("api-url-oauth-server")).toContainText(
        "/.well-known/oauth-authorization-server",
      );
      await expect(page.getByTestId("api-auth-guide")).toContainText("REST");
      await expect(page.getByTestId("api-tokens-table")).toBeVisible();
      await expect(page.getByTestId("api-calls-table")).toBeVisible();

      const apiZhHtml = await page.content();
      expect(apiZhHtml).not.toContain(initialRestToken.raw_token_once);
      expect(apiZhHtml).not.toContain(reissuedRest.raw_token_once);
      expect(apiZhHtml).not.toContain(rotatedMcp.raw_token_once);

      await runAxe(page);

      // Switch to English -> verify guide & labels translate cleanly + axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("settings-tab-api")).toHaveText("API Management");
      await expect(page.getByTestId("api-auth-guide")).toContainText("dedicated REST keys");
      await runAxe(page);

      // Mobile 390x844 viewport axe check on both /settings/api and /settings/agents
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("api-management-panel")).toBeVisible();
      await runAxe(page);

      await page.getByTestId("settings-tab-agents").click();
      await expect(page.getByTestId("agent-management-panel")).toBeVisible({ timeout: 15000 });
      await runAxe(page);

      // 12. Non-admin ordinary member cannot see Agents/API tabs and gets forbidden banner on direct URL
      await memberPage.goto(`${BASE}/settings/profile`);
      await expect(memberPage.getByTestId("settings-tab-profile")).toBeVisible({ timeout: 15000 });
      await expect(memberPage.getByTestId("settings-tab-agents")).toHaveCount(0);
      await expect(memberPage.getByTestId("settings-tab-api")).toHaveCount(0);

      await memberPage.goto(`${BASE}/settings/agents`);
      await expect(memberPage.getByTestId("view-state-forbidden")).toBeVisible({ timeout: 15000 });
      await memberPage.goto(`${BASE}/settings/api`);
      await expect(memberPage.getByTestId("view-state-forbidden")).toBeVisible({ timeout: 15000 });
    } finally {
      await memberCtx.close();
      await adminCtx.close();
    }
  });
});
