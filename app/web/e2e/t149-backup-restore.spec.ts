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

test.describe("T149 Bilingual Backup Management, Isolated Site Restore Drill, Full-Site Restore & Post-Restore Quarantine", () => {
  test("verifies non-admin RBAC denial, full backup, isolated drill, full-site restore invalidating old session, owner local recovery, quarantine review (account verify + outbound confirm), zh-CN/en & 390x844 axe 0 violations", async ({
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
            team_name: "Nookrel T149 Team",
            admin_username: "admin149",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect([201, 409]).toContain(sr.status());
      }

      let loggedIn = false;
      for (const candidate of [
        "admin149",
        "admin147",
        "admin146",
        "admin145",
        "admin144",
        "admin143",
        "admin48",
        "admin",
      ]) {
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
      ).json()) as { csrf_token?: string; user?: { username: string } };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // 2. Seed ordinary member alice (with active session), project, task, doc, table, and an enabled automation rule
      const suf = Date.now().toString().slice(-6);
      const aliceUser = `alice149_${suf}`;
      const aliceRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: aliceUser, password: "AlicePassword123!" },
        headers: adminHeaders,
      });
      expect(aliceRes.status(), await aliceRes.text()).toBe(201);
      const aliceUid = ((await aliceRes.json()) as { user_uid: string }).user_uid;

      // Login as alice, change initial password, and re-login (password change revokes old session)
      const aliceL1 = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: aliceUser, password: "AlicePassword123!" },
        headers: { origin },
      });
      expect(aliceL1.status()).toBe(200);
      const aliceSt1 = (await (
        await memberPage.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string };
      const alicePw = await memberPage.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: { current_password: "AlicePassword123!", new_password: "AlicePassword456!" },
        headers: { origin, "X-CSRF-Token": String(aliceSt1.csrf_token ?? "") },
      });
      expect(alicePw.status()).toBe(200);
      const aliceL2 = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: aliceUser, password: "AlicePassword456!" },
        headers: { origin },
      });
      expect(aliceL2.status()).toBe(200);

      // 3. Ordinary member RBAC checks: Backups tab absent + direct /settings/backups denied + API 403
      await memberPage.goto(`${BASE}/settings/profile`);
      await expect(memberPage.getByTestId("settings-tab-profile")).toBeVisible({ timeout: 15000 });
      await expect(memberPage.getByTestId("settings-tab-backups")).toHaveCount(0);

      await memberPage.goto(`${BASE}/settings/backups`);
      await expect(memberPage.getByTestId("view-state-forbidden")).toBeVisible({ timeout: 15000 });
      await expect(memberPage.getByTestId("backup-management-panel")).toHaveCount(0);

      const memberBackupApi = await memberPage.request.get(`${BASE}/api/v1/admin/backups`);
      expect(memberBackupApi.status()).toBe(403);

      // 4. Seed project content + enabled automation rule before backup
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T149RestoreProj-${suf}`, description: "Site restore verification project" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
        data: { subject_kind: "human", subject_uid: aliceUid, role: "editor" },
        headers: adminHeaders,
      });

      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tasks`, {
        data: { title: `Pre-backup Task ${suf}`, assignee_uid: aliceUid },
        headers: adminHeaders,
      });

      await page.request.post(`${BASE}/api/v1/projects/${projectUid}/docs`, {
        data: {
          title: `Pre-backup Doc ${suf}`,
          blocks: [
            {
              block_type: "paragraph",
              attrs: {},
              content: [{ type: "text", text: `Restorable FTS5 keyword_${suf}` }],
            },
          ],
        },
        headers: adminHeaders,
      });

      const ruleRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/automations`, {
        data: {
          name: `RestorePauseRule-${suf}`,
          trigger_type: "schedule",
          schedule_spec: { cadence: "daily", hour: 9, minute: 0 },
          timezone: "UTC",
          action_type: "notify",
          action_config: { message: "Check restore pause" },
          executor_kind: "human",
          executor_uid: aliceUid,
          approval_threshold: "always_preview",
        },
        headers: adminHeaders,
      });
      expect(ruleRes.status(), await ruleRes.text()).toBe(201);
      const ruleUid = ((await ruleRes.json()) as { rule_uid?: string }).rule_uid ?? "";
      expect(ruleUid).toBeTruthy();

      const toggleRuleRes = await page.request.post(
        `${BASE}/api/v1/automations/${ruleUid}/toggle`,
        {
          data: { enabled: true },
          headers: adminHeaders,
        },
      );
      expect(toggleRuleRes.status(), await toggleRuleRes.text()).toBe(200);

      // 5. Admin visits /settings/backups -> runs full backup -> runs isolated restore drill
      await page.goto(`${BASE}/settings/backups`);
      await expect(page.getByTestId("backup-management-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("settings-tab-backups")).toBeVisible();
      await runAxe(page);

      const runFullP = page.waitForResponse(
        (r) => r.url().endsWith("/api/v1/admin/backups/run") && r.request().method() === "POST",
      );
      await page.getByTestId("backup-run-full-btn").click();
      const runFullRes = await runFullP;
      expect(runFullRes.status(), await runFullRes.text()).toBe(201);
      const fullBackup = (await runFullRes.json()) as { backup_id: string; status: string };
      expect(fullBackup.status).toBe("published");
      const backupId = fullBackup.backup_id;

      await expect(page.getByTestId(`backup-row-${backupId}`)).toBeVisible({ timeout: 15000 });

      const drillP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/admin/backups/${backupId}/restore-drill`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`backup-drill-${backupId}`).click();
      const drillRes = await drillP;
      expect(drillRes.status(), await drillRes.text()).toBe(200);
      const drillJson = (await drillRes.json()) as { ok: boolean; members_checked: number };
      expect(drillJson.ok).toBe(true);
      expect(drillJson.members_checked).toBeGreaterThanOrEqual(2);

      await expect(page.getByTestId("restore-drill-result")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("restore-drill-result")).toHaveAttribute(
        "data-drill-ok",
        "true",
      );

      // 6. Post-backup mutation: disable alice so independent account-change/revocation log captures it
      const disRes = await page.request.post(`${BASE}/api/v1/admin/members/disable`, {
        data: { target_user_uid: aliceUid },
        headers: adminHeaders,
      });
      expect([200, 204], await disRes.text()).toContain(disRes.status());

      // 7. Execute full-site restore via UI -> verify old session rejected (401) -> complete owner local recovery
      await page.getByTestId(`backup-restore-open-${backupId}`).click();
      await expect(page.getByTestId("restore-confirm-panel")).toBeVisible();
      await page.getByTestId("restore-confirm-phrase-input").fill("RESTORE");

      const execP = page.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/admin/backups/${backupId}/restore-execute`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("restore-execute-confirm-btn").click();
      const execRes = await execP;
      expect(execRes.status(), await execRes.text()).toBe(200);
      const execJson = (await execRes.json()) as {
        ok: boolean;
        pre_restore_backup_id: string;
        previous_auth_generation: number;
        new_auth_generation: number;
        owner_recovery_code: string;
        fts_rebuilt: boolean;
      };
      expect(execJson.ok).toBe(true);
      expect(execJson.pre_restore_backup_id).toBeTruthy();
      expect(execJson.new_auth_generation).toBeGreaterThan(execJson.previous_auth_generation);
      expect(execJson.owner_recovery_code).toBeTruthy();
      expect(execJson.fts_rebuilt).toBe(true);

      await expect(page.getByTestId("restore-executed-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("owner-recovery-code")).toContainText(
        execJson.owner_recovery_code,
      );
      await expect(page.getByTestId("restore-pre-backup-id")).toContainText(
        execJson.pre_restore_backup_id,
      );

      // Verify old admin session is immediately rejected (401) before owner recovery
      const oldSessCheck = await page.request.get(`${BASE}/api/v1/admin/backups`);
      expect(oldSessCheck.status()).toBe(401);

      // Complete owner local recovery via the inline Owner Recovery Form
      await expect(page.getByTestId("owner-recovery-form")).toBeVisible();
      const recoverP = page.waitForResponse(
        (r) =>
          r.url().endsWith("/api/v1/admin/backups/restore/owner-recover") &&
          r.request().method() === "POST",
      );
      await page.getByTestId("owner-recover-submit-btn").click();
      const recoverRes = await recoverP;
      expect(recoverRes.status(), await recoverRes.text()).toBe(200);

      // 8. Inspect quarantine panel: pre_restore_backup_id, bumped auth_generation, FTS5 rebuilt, disabled account & paused automation
      await expect(page.getByTestId("restore-quarantine-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("restore-quarantine-panel")).toHaveAttribute(
        "data-quarantine-active",
        "true",
      );
      await expect(page.getByTestId("quarantine-pre-backup")).toContainText(
        execJson.pre_restore_backup_id,
      );
      await expect(page.getByTestId("quarantine-auth-gen")).toContainText(
        String(execJson.new_auth_generation),
      );
      await expect(page.getByTestId("quarantine-fts-status")).toContainText("已重建");

      // Re-enable disabled account alice with temporary password
      const aliceRow = page.getByTestId(`disabled-account-row-${aliceUser}`);
      await expect(aliceRow).toBeVisible({ timeout: 15000 });
      await page
        .getByTestId(`verify-account-pwd-${aliceUser}`)
        .fill("AliceTempRecover123!");
      const verifyAcctP = page.waitForResponse(
        (r) =>
          r.url().endsWith("/api/v1/admin/backups/restore/verify-account") &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`verify-account-btn-${aliceUser}`).click();
      expect((await verifyAcctP).status()).toBe(200);

      // Confirm paused automation outbound item
      const confirmOutBtn = page.getByTestId(`confirm-outbound-automations-${ruleUid}`);
      await expect(confirmOutBtn).toBeVisible({ timeout: 15000 });
      const confirmOutP = page.waitForResponse(
        (r) =>
          r.url().endsWith("/api/v1/admin/backups/restore/confirm-outbound") &&
          r.request().method() === "POST",
      );
      await confirmOutBtn.click();
      expect((await confirmOutP).status()).toBe(200);

      // Axe check in zh-CN desktop with quarantine panel visible
      await runAxe(page);

      // 9. Switch to EN + 390x844 mobile viewport & verify bilingual UI + 0 axe violations
      const freshSt = (await (
        await page.request.get(`${BASE}/api/v1/auth/status`)
      ).json()) as { csrf_token?: string };
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers: { origin, "X-CSRF-Token": String(freshSt.csrf_token ?? "") },
      });

      await page.setViewportSize({ width: 390, height: 844 });
      await page.goto(`${BASE}/settings/backups`);
      await expect(page.getByTestId("backup-management-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("backup-management-panel")).toContainText(
        "Instance Backup & Isolated Site Restore Center",
      );
      await expect(page.getByTestId("restore-quarantine-panel")).toBeVisible();
      await runAxe(page);
    } finally {
      await memberCtx.close();
      await adminCtx.close();
    }
  });
});
