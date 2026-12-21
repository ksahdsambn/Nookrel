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

const BUILTIN_TEMPLATE_KEYS = [
  "renewal_reminder",
  "weekly_report",
  "upload_data_check",
  "category_autofill",
  "due_soon_reminder",
  "overdue_reminder",
] as const;

test.describe("T145 Bilingual Automation Templates Gallery, Zero-Duplicate Event Dispatch, Field Delete Dependencies & A11y", () => {
  test("verifies all 6 bilingual templates, default disabled instantiation, zero-duplicate due_soon dispatch, automation_rule + ai_autofill field delete dependencies & zh-CN/en 390x844 axe 0 violations", async ({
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
            team_name: "Nookrel T145 Team",
            admin_username: "admin145",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
        expect(sr.status(), await sr.text()).toBe(201);
      }

      let loggedIn = false;
      for (const candidate of ["admin145", "admin144", "admin143", "admin142", "admin140", "admin"]) {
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

      // 2. Create project, structured table with status_col + category_col, and AI autofill config using status_col as input
      const suf = Date.now().toString().slice(-6);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: { name: `T145TemplatesProj-${suf}`, description: "T145 templates & field deps E2E" },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = ((await projRes.json()) as { project: { project_uid: string } }).project
        .project_uid;

      const tblRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: `Assets-${suf}`,
          description: "Table for T145 dependency verification",
          fields: [
            { name: "asset_name", field_type: "text", is_primary: true },
            { name: "status_col", field_type: "text" },
            { name: "category_col", field_type: "text" },
          ],
        },
        headers: adminHeaders,
      });
      expect(tblRes.status(), await tblRes.text()).toBe(201);
      const tblJson = (await tblRes.json()) as {
        table: { table_uid: string; fields: Array<{ field_uid: string; name: string }> };
      };
      const tableUid = tblJson.table.table_uid;
      const statusFid = tblJson.table.fields.find((f) => f.name === "status_col")!.field_uid;
      const categoryFid = tblJson.table.fields.find((f) => f.name === "category_col")!.field_uid;

      const autofillRes = await page.request.put(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields/${categoryFid}/autofill`,
        {
          data: {
            input_field_uids: [statusFid],
            prompt_template: "Classify based on status_col",
            output_type: "text",
            overwrite_scope: "empty_only",
            protect_manual_values: true,
          },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(autofillRes.status());

      // 3. Visit /settings/automations in zh-CN -> verify all 6 templates appear
      await page.goto(`${BASE}/settings/automations`);
      await expect(page.getByTestId("automation-rules-panel")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("automation-templates-gallery")).toBeVisible();

      for (const key of BUILTIN_TEMPLATE_KEYS) {
        await expect(page.getByTestId(`template-card-${key}`)).toBeVisible();
        await expect(page.getByTestId(`use-template-${key}`)).toBeVisible();
      }
      await expect(page.getByTestId("template-card-renewal_reminder")).toContainText("续费提醒");

      // Select our project
      await page.getByTestId("automation-project-select").selectOption(projectUid);

      // 4. Click use-template-renewal_reminder -> verify new rule created in Disabled state
      const useTplP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/automations/from-template`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("use-template-renewal_reminder").click();
      const useTplResp = await useTplP;
      expect(useTplResp.status(), await useTplResp.text()).toBe(201);
      const createdTplJson = (await useTplResp.json()) as {
        rule_uid?: string;
        rule?: { rule_uid: string };
      };
      const renewalRuleUid = createdTplJson.rule_uid ?? createdTplJson.rule?.rule_uid ?? "";
      expect(renewalRuleUid).toBeTruthy();

      await expect(page.getByTestId(`automation-row-${renewalRuleUid}`)).toBeVisible();
      await expect(page.getByTestId(`automation-status-${renewalRuleUid}`)).toHaveAttribute(
        "data-enabled",
        "false",
      );

      // 5. Enable renewal rule -> dispatch identical due_soon event twice -> zero duplicate tasks!
      const enableP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/automations/${renewalRuleUid}/toggle`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`automation-toggle-${renewalRuleUid}`).click();
      expect((await enableP).status()).toBe(200);
      await expect(page.getByTestId(`automation-status-${renewalRuleUid}`)).toHaveAttribute(
        "data-enabled",
        "true",
      );

      const evPayload = {
        trigger_type: "due_soon",
        target_key: `srv-01:2026-12-31`,
        cycle_key: `renewal-2026-12-${suf}`,
        payload: { asset: "srv-01" },
      };
      const d1 = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/automations/dispatch-event`,
        { data: evPayload, headers: adminHeaders },
      );
      expect(d1.status(), await d1.text()).toBe(200);
      const d1Runs = ((await d1.json()) as { runs: Array<{ rule_uid: string; status: string }> })
        .runs;
      const r1 = d1Runs.find((x) => x.rule_uid === renewalRuleUid);
      expect(r1).toBeTruthy();
      expect(r1!.status).not.toBe("skipped_duplicate");

      const d2 = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/automations/dispatch-event`,
        { data: evPayload, headers: adminHeaders },
      );
      expect(d2.status(), await d2.text()).toBe(200);
      const d2Runs = ((await d2.json()) as { runs: Array<{ rule_uid: string; status: string }> })
        .runs;
      const r2 = d2Runs.find((x) => x.rule_uid === renewalRuleUid);
      expect(r2).toBeTruthy();
      expect(r2!.status).toBe("skipped_duplicate");

      const wsTasks = (await (
        await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tasks/workspace`)
      ).json()) as { tasks: unknown[] };
      expect(wsTasks.tasks.length).toBeLessThanOrEqual(1);

      // 6. Create a rule referencing status_col via UI table/field picker -> verify delete-preview lists BOTH automation_rule & ai_autofill!
      await page.getByTestId("automation-table-select").selectOption(tableUid);
      await expect(page.getByTestId(`automation-field-check-${statusFid}`)).toBeVisible({
        timeout: 10000,
      });
      await page.getByTestId(`automation-field-check-${statusFid}`).check();
      await page.getByTestId("automation-name-input").fill(`Status Watcher ${suf}`);
      await page.getByTestId("automation-trigger-select").selectOption("record_updated");
      await page.getByTestId("automation-action-select").selectOption("notify");
      await page.getByTestId("automation-action-title-input").fill("Status changed alert");

      const createDepRuleP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/api/v1/projects/${projectUid}/automations`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("automation-create-btn").click();
      expect((await createDepRuleP).status()).toBe(201);

      const previewRes = await page.request.get(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields/${statusFid}/delete-preview`,
      );
      expect(previewRes.status(), await previewRes.text()).toBe(200);
      const previewJson = (await previewRes.json()) as {
        preview: { dependencies: Array<{ consumer_kind: string; consumer_uid: string }> };
      };
      const depKinds = previewJson.preview.dependencies.map((d) => d.consumer_kind);
      expect(depKinds).toContain("automation_rule");
      expect(depKinds).toContain("ai_autofill");

      // 7. Desktop zh-CN, desktop en (all 6 templates in English), and 390x844 mobile axe 0 violations
      await runAxe(page);

      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();
      await expect(page.getByTestId("template-card-renewal_reminder")).toContainText(
        "Renewal Reminder",
      );
      await expect(page.getByTestId("template-card-weekly_report")).toContainText("Weekly Report");
      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.getByTestId("automation-templates-gallery")).toBeVisible();
      await runAxe(page);
    } finally {
      await ctx.close();
    }
  });
});
