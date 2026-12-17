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

test.describe("T151 Runtime Status, Tiered Alerts, Sanitized Logs & Audit Trace, Degraded Compute & Exhaustive Settings RBAC", () => {
  test("verifies exhaustive ordinary-member RBAC across Avatar menu & all admin settings URLs, admin 12 metrics + 7-part storage, request_id trace scrubbing, degraded-mode guard, zh-CN/en & 390x844 axe 0 violations", async ({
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
            team_name: "Nookrel T151 Team",
            admin_username: "admin151",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect([201, 409]).toContain(sr.status());
      }

      let loggedIn = false;
      for (const candidate of [
        "admin151",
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
      ).json()) as { csrf_token?: string };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers: adminHeaders,
      });

      // 2. Create ordinary human member alice & activate session (change password + re-login)
      const suf = Date.now().toString().slice(-6);
      const aliceUser = `alice151_${suf}`;
      const aliceRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: aliceUser, password: "AlicePassword123!" },
        headers: adminHeaders,
      });
      expect(aliceRes.status(), await aliceRes.text()).toBe(201);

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

      // 3. Exhaustive PRD §2.2#6 RBAC Matrix for Ordinary Member
      await memberPage.goto(`${BASE}/settings/profile`);
      await expect(memberPage.getByTestId("settings-tab-profile")).toBeVisible({ timeout: 15000 });
      await expect(memberPage.getByTestId("settings-tab-security")).toBeVisible();

      // Avatar menu: only personal buttons, ZERO admin buttons
      await memberPage.getByTestId("tool-avatar").click();
      await expect(memberPage.getByTestId("open-settings-btn")).toBeVisible();
      await expect(memberPage.getByTestId("open-account-btn")).toBeVisible();
      for (const adminBtn of [
        "open-settings-agents-btn",
        "open-settings-api-btn",
        "open-settings-automations-btn",
        "open-settings-migration-btn",
        "open-settings-backups-btn",
        "open-settings-status-btn",
      ]) {
        await expect(memberPage.getByTestId(adminBtn)).toHaveCount(0);
      }
      await memberPage.getByTestId("tool-avatar").click();

      // Settings nav: ZERO admin tabs & ZERO workspace basic settings form
      for (const adminTab of [
        "settings-tab-members",
        "settings-tab-agents",
        "settings-tab-api",
        "settings-tab-automations",
        "settings-tab-migration",
        "settings-tab-backups",
        "settings-tab-status",
        "settings-tab-models",
      ]) {
        await expect(memberPage.getByTestId(adminTab)).toHaveCount(0);
      }
      await expect(memberPage.getByTestId("workspace-basic-settings-form")).toHaveCount(0);

      // Direct navigation to EVERY admin settings URL MUST render forbidden & zero admin panels
      for (const adminPath of [
        "/settings/basic",
        "/settings/members",
        "/settings/models",
        "/settings/agents",
        "/settings/api",
        "/settings/automations",
        "/settings/migration",
        "/settings/backups",
        "/settings/status",
      ]) {
        await memberPage.goto(`${BASE}${adminPath}`);
        await expect(memberPage.getByTestId("view-state-forbidden")).toBeVisible({
          timeout: 15000,
        });
        await expect(memberPage.getByTestId("runtime-status-panel")).toHaveCount(0);
        await expect(memberPage.getByTestId("backup-management-panel")).toHaveCount(0);
        await expect(memberPage.getByTestId("workspace-basic-settings-form")).toHaveCount(0);
      }

      // Direct admin observability API endpoints MUST return 403 for ordinary member
      for (const apiPath of [
        "/api/v1/admin/status",
        "/api/v1/admin/logs",
        "/api/v1/admin/audit",
      ]) {
        const res = await memberPage.request.get(`${BASE}${apiPath}`);
        expect(res.status(), apiPath).toBe(403);
      }

      // 4. Admin opens /settings/status -> verify all 12 metrics & 7-part storage breakdown render
      await page.goto(`${BASE}/settings/status`);
      await expect(page.getByTestId("runtime-status-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("settings-tab-status")).toBeVisible();

      for (const metricId of [
        "metric-http-latency",
        "metric-error-rate",
        "metric-save-conflicts",
        "metric-queue-backlog",
        "metric-model-usage",
        "metric-process-memory",
        "metric-sqlite-lock",
        "metric-render-duration",
        "metric-backup-freshness",
        "metric-degraded-compute",
        "metric-storage-usage",
        "metric-active-alerts",
      ]) {
        await expect(page.getByTestId(metricId)).toBeVisible();
      }

      for (const storageId of [
        "storage-part-main-db",
        "storage-part-wal",
        "storage-part-fts",
        "storage-part-audit",
        "storage-part-attachments",
        "storage-part-staging",
        "storage-part-backups",
      ]) {
        await expect(page.getByTestId(storageId)).toBeVisible();
      }

      // Axe check on /settings/status (zh-CN desktop)
      await runAxe(page);

      // 5. Trigger traced anomaly with embedded fake secret canary -> locate by request_id -> verify 100% scrubbed
      const secretCanary = `sk-t151-e2e-canary-${suf}`;
      await page.getByTestId("status-anomaly-kind-select").selectOption("model_failure");
      await page
        .getByTestId("status-anomaly-detail-input")
        .fill(`E2E trace drill Bearer ${secretCanary}`);

      const anomP = page.waitForResponse(
        (r) =>
          r.url().endsWith("/api/v1/admin/status/simulate-anomaly") &&
          r.request().method() === "POST",
      );
      await page.getByTestId("status-anomaly-trigger-btn").click();
      const anomRes = await anomP;
      expect(anomRes.status(), await anomRes.text()).toBe(200);
      const anomJson = (await anomRes.json()) as {
        request_id: string;
        alert: { id: string };
      };
      const drillReqId = anomJson.request_id;
      expect(drillReqId).toBeTruthy();

      await expect(page.getByTestId("status-last-request-id")).toHaveText(drillReqId, {
        timeout: 15000,
      });

      // Locate logs & audit by exact request_id
      await page.getByTestId("status-locate-by-req-btn").click();
      await expect(page.getByTestId("status-logs-table")).toContainText(drillReqId, {
        timeout: 15000,
      });
      await expect(page.getByTestId("status-audit-table")).toContainText(drillReqId, {
        timeout: 15000,
      });

      // Verify ZERO raw secret canary leakage in logs or audit tables!
      const logsText = (await page.getByTestId("status-logs-table").textContent()) ?? "";
      const auditText = (await page.getByTestId("status-audit-table").textContent()) ?? "";
      expect(logsText).not.toContain(secretCanary);
      expect(auditText).not.toContain(secretCanary);

      // Acknowledge the triggered alert
      const ackBtn = page.getByTestId(`status-alert-ack-${anomJson.alert.id}`);
      if ((await ackBtn.count()) > 0) {
        const ackP = page.waitForResponse(
          (r) =>
            r.url().includes(`/api/v1/admin/alerts/${anomJson.alert.id}/ack`) &&
            r.request().method() === "POST",
        );
        await ackBtn.click();
        expect((await ackP).status()).toBe(200);
      }

      // 6. Toggle Degraded-Compute Protection ON -> normal CRUD & backups stay available, heavy export returns 503
      await page
        .getByTestId("status-degraded-reason-input")
        .fill(`E2E storage drill ${suf}`);
      const degOnP = page.waitForResponse(
        (r) =>
          r.url().endsWith("/api/v1/admin/status/degraded-mode") &&
          r.request().method() === "POST",
      );
      await page.getByTestId("status-degraded-toggle-btn").click();
      expect((await degOnP).status()).toBe(200);
      await expect(page.getByTestId("status-degraded-badge")).toHaveAttribute(
        "data-degraded-active",
        "true",
      );
      await expect(page.getByTestId("status-degraded-rw-badge")).toBeVisible();
      await expect(page.getByTestId("status-degraded-restore-badge")).toBeVisible();

      // Normal CRUD works under degraded mode
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `DegradedOkProj-${suf}` },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const puid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;
      const taskRes = await page.request.post(`${BASE}/api/v1/projects/${puid}/tasks`, {
        data: { title: `DegradedOkTask-${suf}` },
        headers: adminHeaders,
      });
      expect([200, 201]).toContain(taskRes.status());

      // Backup/restore channel remains available under degraded mode
      const bkRes = await page.request.get(`${BASE}/api/v1/admin/backups`);
      expect(bkRes.status()).toBe(200);

      // Heavy compute (project export) is guarded with 503 under degraded mode
      const heavyRes = await page.request.post(`${BASE}/api/v1/projects/${puid}/exports`, {
        data: {},
        headers: adminHeaders,
      });
      expect(heavyRes.status()).toBe(503);

      // Restore normal mode cleanly
      const degOffP = page.waitForResponse(
        (r) =>
          r.url().endsWith("/api/v1/admin/status/degraded-mode") &&
          r.request().method() === "POST",
      );
      await page.getByTestId("status-degraded-toggle-btn").click();
      expect((await degOffP).status()).toBe(200);
      await expect(page.getByTestId("status-degraded-badge")).toHaveAttribute(
        "data-degraded-active",
        "false",
      );

      // 7. Bilingual EN + 390x844 mobile viewport & 0 axe violations
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers: adminHeaders,
      });
      await page.setViewportSize({ width: 390, height: 844 });
      await page.goto(`${BASE}/settings/status`);
      await expect(page.getByTestId("runtime-status-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("runtime-status-panel")).toContainText(
        "Runtime Status, Tiered Alerts & Security Audit Center",
      );
      await runAxe(page);
    } finally {
      await memberCtx.close();
      await adminCtx.close();
    }
  });
});
