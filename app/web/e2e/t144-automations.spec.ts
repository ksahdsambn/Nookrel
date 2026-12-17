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

test.describe("T144 Bilingual Automation Rules Engine UI, Dry-Run Simulation, Backfill Dedupe, Pause Persistence & A11y", () => {
  test("verifies default disabled rule, zero-write simulation, enable with next_run_at_ms, backfill per-target dedupe, pause reload persistence, non-admin forbidden & zh-CN/en 390x844 axe 0 violations", async ({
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
            team_name: "Nookrel T144 Team",
            admin_username: "admin144",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin144", "admin143", "admin142", "admin141", "admin140", "admin"]) {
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

      const suf = Date.now().toString().slice(-6);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T144AutoProj-${suf}`, description: "T144 Automations E2E" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      // Provision non-admin ordinary member (with password changed + re-logged in)
      const bobUser = `bob144_${suf}`;
      const bobCreate = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: { username: bobUser, password: "BobPassword123!" },
        headers: adminHeaders,
      });
      expect(bobCreate.status(), await bobCreate.text()).toBe(201);

      const bobLogin1 = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: bobUser, password: "BobPassword123!" },
        headers: { origin },
      });
      expect(bobLogin1.status()).toBe(200);
      const bobSt = (await (await memberPage.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const bobPw = await memberPage.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: { current_password: "BobPassword123!", new_password: "BobPassword456!" },
        headers: { origin, "X-CSRF-Token": String(bobSt.csrf_token ?? "") },
      });
      expect(bobPw.status()).toBe(200);
      const bobLogin2 = await memberPage.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: bobUser, password: "BobPassword456!" },
        headers: { origin },
      });
      expect(bobLogin2.status()).toBe(200);

      // 2. Visit /settings/automations and create daily America/New_York create_task rule
      await page.goto(`${BASE}/settings/automations`);
      await expect(page.getByTestId("automation-rules-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("settings-tab-automations")).toBeVisible();

      await page.getByTestId("automation-project-select").selectOption(projectUid);
      await page.getByTestId("automation-name-input").fill(`NYC Daily Renewal ${suf}`);
      await page.getByTestId("automation-desc-input").fill("DST-safe daily renewal check");
      await page.getByTestId("automation-trigger-select").selectOption("schedule");
      await page.getByTestId("automation-cadence-select").selectOption("daily");
      await page.getByTestId("automation-timezone-select").selectOption("America/New_York");
      await page.getByTestId("automation-action-select").selectOption("create_task");
      await page.getByTestId("automation-action-title-input").fill(`续费巡检任务-${suf}`);

      const createP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/automations`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("automation-create-btn").click();
      const createResp = await createP;
      expect(createResp.status(), await createResp.text()).toBe(201);
      const createdJson = (await createResp.json()) as {
        rule_uid?: string;
        enabled?: boolean;
        rule?: { rule_uid: string; enabled: boolean };
      };
      const ruleUid = createdJson.rule_uid ?? createdJson.rule?.rule_uid ?? "";
      expect(ruleUid).toBeTruthy();

      // Assert default disabled
      await expect(page.getByTestId(`automation-row-${ruleUid}`)).toBeVisible();
      await expect(page.getByTestId(`automation-status-${ruleUid}`)).toHaveAttribute(
        "data-enabled",
        "false",
      );

      // 3. Simulate (Dry Run) -> assert simulated result AND zero business tasks created!
      const simP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/automations/${ruleUid}/simulate`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`automation-simulate-${ruleUid}`).click();
      expect((await simP).status()).toBe(200);
      await expect(page.getByTestId("automation-sim-result")).toBeVisible();
      await expect(page.getByTestId("automation-sim-result")).toContainText("simulated");

      const wsAfterSim = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/workspace`)
      ).json()) as { tasks: unknown[] };
      expect(wsAfterSim.tasks.length).toBe(0);

      // 4. Enable rule -> assert enabled & next_run_at_ms displayed
      const enableP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/automations/${ruleUid}/toggle`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`automation-toggle-${ruleUid}`).click();
      expect((await enableP).status()).toBe(200);
      await expect(page.getByTestId(`automation-status-${ruleUid}`)).toHaveAttribute(
        "data-enabled",
        "true",
      );
      await expect(page.getByTestId(`automation-next-run-${ruleUid}`)).not.toContainText("未调度");

      // 5. Manual Backfill for asset-01 -> repeat asset-01 (skipped_duplicate) -> asset-02 (distinct target runs!)
      await page.getByTestId(`automation-backfill-target-${ruleUid}`).fill("asset-01");
      const bf1P = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/automations/${ruleUid}/backfill`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`automation-backfill-${ruleUid}`).click();
      expect((await bf1P).status()).toBe(200);

      await expect(page.getByTestId("automation-runs-table")).toBeVisible();
      await expect(
        page.getByTestId("automation-runs-table").locator("tbody tr", { hasText: "asset-01" }),
      ).toHaveCount(1);

      // Same target asset-01 in same cycle -> skipped_duplicate!
      const bf2P = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/automations/${ruleUid}/backfill`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`automation-backfill-${ruleUid}`).click();
      expect((await bf2P).status()).toBe(200);
      await expect(
        page
          .getByTestId("automation-runs-table")
          .locator('tbody tr[data-run-status="skipped_duplicate"]', { hasText: "asset-01" }),
      ).toHaveCount(1);

      // Distinct target asset-02 in same cycle -> runs independently (NOT skipped_duplicate)!
      await page.getByTestId(`automation-backfill-target-${ruleUid}`).fill("asset-02");
      const bf3P = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/automations/${ruleUid}/backfill`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`automation-backfill-${ruleUid}`).click();
      expect((await bf3P).status()).toBe(200);
      const asset2Row = page
        .getByTestId("automation-runs-table")
        .locator("tbody tr", { hasText: "asset-02" })
        .first();
      await expect(asset2Row).toBeVisible();
      await expect(asset2Row).not.toHaveAttribute("data-run-status", "skipped_duplicate");

      // 6. Pause rule -> reload -> verify paused state persists
      const pauseP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/automations/${ruleUid}/toggle`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`automation-toggle-${ruleUid}`).click();
      expect((await pauseP).status()).toBe(200);
      await expect(page.getByTestId(`automation-status-${ruleUid}`)).toHaveAttribute(
        "data-enabled",
        "false",
      );

      await page.reload();
      await expect(page.getByTestId("automation-rules-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId(`automation-status-${ruleUid}`)).toHaveAttribute(
        "data-enabled",
        "false",
      );

      // 7. Bilingual zh-CN -> en + desktop & 390x844 mobile axe-core 0 violations
      await page.getByTestId(`automation-runs-btn-${ruleUid}`).click();
      await expect(page.getByTestId("automation-runs-table")).toBeVisible();
      await runAxe(page);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("settings-tab-automations")).toHaveText("Automations");
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("automation-rules-panel")).toBeVisible();
      await runAxe(page);

      // 8. Non-admin member cannot see tab & gets forbidden banner on direct navigation
      await memberPage.goto(`${BASE}/settings/profile`);
      await expect(memberPage.getByTestId("settings-tab-profile")).toBeVisible({ timeout: 15000 });
      await expect(memberPage.getByTestId("settings-tab-automations")).toHaveCount(0);
      await memberPage.goto(`${BASE}/settings/automations`);
      await expect(memberPage.getByTestId("view-state-forbidden")).toBeVisible({ timeout: 15000 });
    } finally {
      await memberCtx.close();
      await adminCtx.close();
    }
  });
});
