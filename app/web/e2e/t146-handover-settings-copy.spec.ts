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

test.describe("T146 Settings Consolidation, Offboarding Handover w/ Service-Identity Reconfirmation, Project Copy Isolation & A11y", () => {
  test("verifies workspace settings, 8 admin settings tabs, expanded offboarding handover + Agent reconfirm gate, safe project copy, migration panel, non-admin RBAC & zh-CN/en 390x844 axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const memberCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await adminCtx.newPage();
    const memberPage = await memberCtx.newPage();

    try {
      // 1. Bootstrap or login as root_admin and enforce zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        const sr = await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T146 Team",
            admin_username: "admin146",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin146", "admin145", "admin144", "admin143", "admin48", "admin"]) {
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
      ).json()) as { csrf_token?: string };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // 2. Create human members alice & bob, source project, task, doc, Agent owned by alice, enabled automation, private AI session
      const suf = Date.now().toString().slice(-6);
      const aliceUser = `alice146_${suf}`;
      const bobUser = `bob146_${suf}`;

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
      const bobUid = ((await bobRes.json()) as { user_uid: string }).user_uid;

      // Setup bob active session (change password + re-login)
      const bobL1 = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: bobUser, password: "BobPassword123!" },
        headers: { origin },
      });
      expect(bobL1.status()).toBe(200);
      const bobSt = (await (await memberPage.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const bobPw = await memberPage.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: { current_password: "BobPassword123!", new_password: "BobPassword456!" },
        headers: { origin, "X-CSRF-Token": String(bobSt.csrf_token ?? "") },
      });
      expect(bobPw.status()).toBe(200);
      const bobL2 = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: bobUser, password: "BobPassword456!" },
        headers: { origin },
      });
      expect(bobL2.status()).toBe(200);

      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T146SourceProj-${suf}`, description: "Source project for T146" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
        data: { subject_kind: "human", subject_uid: aliceUid, role: "editor" },
        headers: adminHeaders,
      });
      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
        data: { subject_kind: "human", subject_uid: bobUid, role: "editor" },
        headers: adminHeaders,
      });

      const taskRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tasks`, {
        data: { title: `Alice Open Task ${suf}`, assignee_uid: aliceUid },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(taskRes.status());

      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: {
          title: `Source Doc ${suf}`,
          blocks: [{ block_type: "paragraph", attrs: {}, content: [{ type: "text", text: "Source body" }] }],
        },
        headers: adminHeaders,
      });

      const agentRes = await page.request.post(`${BASE}/api/v1/agents/wizard`, {
        data: {
          display_name: `AliceBot-${suf}`,
          responsibility: "Owned service identity",
          owner_user_uid: aliceUid,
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
      expect(agentRes.status(), await agentRes.text()).toBe(201);
      const agentJson = (await agentRes.json()) as {
        agent: { agent_uid: string };
        issued_tokens_once: Array<{ channel: string; raw_token_once: string }>;
      };
      const agentUid = agentJson.agent.agent_uid;
      const agentRestToken = agentJson.issued_tokens_once.find((t) => t.channel === "rest")!
        .raw_token_once;

      // Create & enable an automation rule owned by alice
      const ruleRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/automations`, {
        data: {
          name: `Alice Auto Rule ${suf}`,
          trigger_type: "schedule",
          schedule_spec: { cadence: "daily", hour: 8, minute: 0 },
          timezone: "UTC",
          action_type: "notify",
          action_config: { message: "Daily ping" },
          executor_kind: "human",
          executor_uid: aliceUid,
          approval_threshold: "always_preview",
        },
        headers: adminHeaders,
      });
      expect(ruleRes.status(), await ruleRes.text()).toBe(201);
      const ruleUid = ((await ruleRes.json()) as { rule_uid?: string; rule?: { rule_uid: string } })
        .rule_uid ?? "";
      expect(ruleUid).toBeTruthy();

      const enableRuleRes = await page.request.post(`${BASE}/api/v1/automations/${ruleUid}/toggle`, {
        data: { enabled: true },
        headers: adminHeaders,
      });
      expect(enableRuleRes.status(), await enableRuleRes.text()).toBe(200);

      // Seed a private AI session on source project
      await page.request.post(`${BASE}/api/v1/ai/sessions`, {
        data: { project_uid: projectUid, title: `Private AI Session ${suf}` },
        headers: adminHeaders,
      });

      // 3. Visit /settings/profile -> verify all 8 admin tabs & update workspace basic settings -> persists on reload
      await page.goto(`${BASE}/settings/profile`);
      await expect(page.getByTestId("workspace-basic-settings-form")).toBeVisible({ timeout: 15000 });
      for (const tab of [
        "settings-tab-profile",
        "settings-tab-security",
        "settings-tab-members",
        "settings-tab-agents",
        "settings-tab-api",
        "settings-tab-automations",
        "settings-tab-migration",
        "settings-tab-models",
      ]) {
        await expect(page.getByTestId(tab)).toBeVisible();
      }

      const customWsName = `Nookrel WS ${suf}`;
      await page.getByTestId("workspace-name-input").fill(customWsName);
      await page.getByTestId("workspace-timezone-input").fill("Asia/Shanghai");
      const wsSaveP = page.waitForResponse(
        (r) => r.url().endsWith("/api/v1/admin/workspace-settings") && r.request().method() === "POST",
      );
      await page.getByTestId("workspace-settings-save-btn").click();
      expect((await wsSaveP).status()).toBe(200);

      await page.reload();
      await expect(page.getByTestId("workspace-name-input")).toHaveValue(customWsName, {
        timeout: 15000,
      });
      await expect(page.getByTestId("workspace-timezone-input")).toHaveValue("Asia/Shanghai");
      await runAxe(page);

      // 4. Visit /settings/members -> open offboarding preview for alice -> verify expanded counts -> handover to bob
      await page.getByTestId("settings-tab-members").click();
      await expect(page.getByTestId(`offboard-${aliceUser.toLowerCase()}`)).toBeVisible({
        timeout: 15000,
      });
      await page.getByTestId(`offboard-${aliceUser.toLowerCase()}`).click();
      await expect(page.getByTestId("offboard-preview-panel")).toBeVisible();
      await expect(page.getByTestId("offboard-counts")).toContainText("1");
      await expect(page.getByTestId("offboard-counts")).toContainText("名下自动化规则");

      await page.getByTestId("handover-to-select").selectOption(bobUid);
      const handoverP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/admin/members/${aliceUid}/handover`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("confirm-handover-btn").click();
      expect((await handoverP).status()).toBe(200);

      // 5. Visit /settings/agents -> verify transferred Agent shows reconfirm badge + paused + REST rejected -> click Reconfirm -> active + REST 200!
      await page.getByTestId("settings-tab-agents").click();
      await expect(page.getByTestId(`agent-row-${agentUid}`)).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`agent-reconfirm-badge-${agentUid}`)).toBeVisible();
      await expect(page.getByTestId(`agent-row-${agentUid}`)).toContainText("paused");

      const blockedRest = await page.request.get(`${BASE}/api/v1/ext/meta`, {
        headers: { Authorization: `Bearer ${agentRestToken}` },
      });
      expect([401, 403]).toContain(blockedRest.status());

      const reconfirmP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/agents/${agentUid}/reconfirm-service-identity`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`agent-reconfirm-btn-${agentUid}`).click();
      expect((await reconfirmP).status()).toBe(200);
      await expect(page.getByTestId(`agent-reconfirm-badge-${agentUid}`)).toHaveCount(0);
      await expect(page.getByTestId(`agent-row-${agentUid}`)).toContainText("active");

      const restoredRest = await page.request.get(`${BASE}/api/v1/ext/meta`, {
        headers: { Authorization: `Bearer ${agentRestToken}` },
      });
      expect(restoredRest.status(), await restoredRest.text()).toBe(200);

      // 6. Copy source project with include_automations + include_ai_context -> copied rule MUST be disabled, zero private sessions copied!
      const copyRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/copy`, {
        data: {
          new_name: `T146CopiedProj-${suf}`,
          include_ai_context: true,
          include_automations: true,
          selection: {
            include_home: true,
            include_fields_and_views: true,
            include_docs: true,
            include_ai_context: true,
            include_automations: true,
          },
        },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(copyRes.status());
      const copiedProjectUid = ((await copyRes.json()) as { project_uid: string }).project_uid;
      expect(copiedProjectUid).toBeTruthy();

      const copiedRulesRes = await page.request.get(
        `${BASE}/api/v1/automations?project_uid=${encodeURIComponent(copiedProjectUid)}`,
      );
      expect(copiedRulesRes.status()).toBe(200);
      const copiedRules = ((await copiedRulesRes.json()) as {
        rules: Array<{ rule_uid: string; enabled: boolean }>;
      }).rules;
      expect(copiedRules.length).toBeGreaterThanOrEqual(1);
      for (const cr of copiedRules) {
        expect(cr.enabled).toBe(false);
      }

      const sessionsAfterCopy = (await (
        await page.request.get(`${BASE}/api/v1/ai/sessions`)
      ).json()) as { sessions: Array<{ project_uid: string }> };
      expect(sessionsAfterCopy.sessions.some((s) => s.project_uid === copiedProjectUid)).toBe(false);

      // 7. Visit /settings/migration -> verify panel loads cleanly + zh-CN/en + 390x844 mobile axe 0 violations
      await page.getByTestId("settings-tab-migration").click();
      await expect(page.getByTestId("migration-settings-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("migration-backup-notice")).toBeVisible();
      await runAxe(page);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("settings-tab-migration")).toHaveText(
        "Data Import & Migration",
      );
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("migration-settings-panel")).toBeVisible();
      await runAxe(page);

      // 8. Non-admin member bob cannot see admin tabs and gets forbidden banner on /settings/migration
      await memberPage.goto(`${BASE}/settings/profile`);
      await expect(memberPage.getByTestId("settings-tab-profile")).toBeVisible({ timeout: 15000 });
      await expect(memberPage.getByTestId("settings-tab-migration")).toHaveCount(0);
      await expect(memberPage.getByTestId("workspace-basic-settings-form")).toHaveCount(0);
      await memberPage.goto(`${BASE}/settings/migration`);
      await expect(memberPage.getByTestId("view-state-forbidden")).toBeVisible({ timeout: 15000 });
    } finally {
      await memberCtx.close();
      await adminCtx.close();
    }
  });
});
