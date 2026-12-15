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

interface TableFieldResp {
  field_uid: string;
  name: string;
  field_type: string;
}

interface TableRecordResp {
  record_uid: string;
  version: number;
  values: Record<string, unknown>;
}

function numericValue(raw: unknown): number {
  if (typeof raw === "number") return raw;
  if (typeof raw === "string") return Number(raw);
  if (raw && typeof raw === "object" && "value" in raw) {
    return Number((raw as { value: unknown }).value);
  }
  return Number.NaN;
}

test.describe("T118 AI Change Plan Preview Drawer, Partial Cancel, Conflict Recovery, Export & Bilingual a11y", () => {
  test("verifies bound metadata, diff filtering & pagination, dependency cancel block, stale conflict reload/keep-copy/repreview (70->75), CSV export, bilingual switch, zero business writes & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin, login, and set locale to zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T118 Team",
            admin_username: "admin118",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin118", "admin114", "admin111", "admin110", "admin106", "admin"]) {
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

      const statusAfterLogin = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      const csrfToken = String(statusAfterLogin.csrf_token ?? "");
      const headers = { origin, "X-CSRF-Token": csrfToken };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // Create a project + structured asset table with 3 device records ($10, $20, $40 => total $70)
      const suf = Date.now().toString().slice(-5);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T118PlanProj-${suf}`,
          description: "T118 change plan preview project",
          timezone: "Asia/Shanghai",
        },
        headers,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = (
        (await projRes.json()) as { project: { project_uid: string } }
      ).project.project_uid;

      const tableRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: "设备月费资产表",
          description: "PRD 15.2 设备月费样例",
          fields: [
            { name: "设备名称", field_type: "text", is_primary: true },
            {
              name: "月费",
              field_type: "decimal",
              config: { scale: 2, rounding: "half_up" },
            },
          ],
        },
        headers,
      });
      expect(tableRes.status(), await tableRes.text()).toBe(201);
      const tableJson = (await tableRes.json()) as {
        table: { table_uid: string; fields: TableFieldResp[] };
      };
      const tableUid = tableJson.table.table_uid;
      const nameField = tableJson.table.fields.find((f) => f.name === "设备名称");
      const amountField = tableJson.table.fields.find((f) => f.name === "月费");
      expect(nameField).toBeDefined();
      expect(amountField).toBeDefined();
      const nameFieldUid = nameField!.field_uid;
      const amountFieldUid = amountField!.field_uid;

      async function createDeviceRecord(deviceName: string, monthlyFee: string): Promise<TableRecordResp> {
        const res = await page.request.post(
          `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
          {
            data: {
              values: {
                [nameFieldUid]: deviceName,
                [amountFieldUid]: monthlyFee,
              },
            },
            headers,
          },
        );
        expect(res.status(), await res.text()).toBe(201);
        return ((await res.json()) as { record: TableRecordResp }).record;
      }

      const rec1 = await createDeviceRecord("甲方设备A", "10");
      const rec2 = await createDeviceRecord("甲方设备B", "20");
      const rec3 = await createDeviceRecord("乙方设备C", "40");

      // Create Change Plan with 3 items (Item 2 depends on Item 1) so limit=2 spans 2 pages & total = 70
      const planTitle = "设备月费汇总变更计划";
      const item1Key = `pit-t118-1-${suf}`;
      const item2Key = `pit-t118-2-${suf}`;
      const item3Key = `pit-t118-3-${suf}`;

      const createPlanRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans`,
        {
          data: {
            title: planTitle,
            channel: "builtin_ai",
            scope: {
              table_uid: tableUid,
              amount_field_uid: amountFieldUid,
              record_uids: [rec1.record_uid, rec2.record_uid, rec3.record_uid],
            },
            expires_in_secs: 3600,
            items: [
              {
                item_key: item1Key,
                resource_kind: "table_record",
                resource_uid: rec1.record_uid,
                action_kind: "update",
                risk_level: "low",
                depends_on_keys: [],
                before: { 设备名称: "甲方设备A", 月费: "10" },
                after: { 设备名称: "甲方设备A", 月费: "10", 报告状态: "甲方设备A-待续费核对" },
                amount_delta: 10,
                token_usage_estimate: 120,
              },
              {
                item_key: item2Key,
                resource_kind: "table_record",
                resource_uid: rec2.record_uid,
                action_kind: "update",
                risk_level: "low",
                depends_on_keys: [item1Key],
                before: { 设备名称: "甲方设备B", 月费: "20" },
                after: { 设备名称: "甲方设备B", 月费: "20", 报告状态: "待续费核对" },
                amount_delta: 20,
                token_usage_estimate: 140,
              },
              {
                item_key: item3Key,
                resource_kind: "table_record",
                resource_uid: rec3.record_uid,
                action_kind: "update",
                risk_level: "normal",
                depends_on_keys: [],
                before: { 设备名称: "乙方设备C", 月费: "40" },
                after: { 设备名称: "乙方设备C", 月费: "40", 报告状态: "30天内跟踪" },
                amount_delta: 40,
                token_usage_estimate: 160,
              },
            ],
          },
          headers,
        },
      );
      expect([200, 201]).toContain(createPlanRes.status());
      const createdPlanJson = (await createPlanRes.json()) as {
        plan: { plan_uid: string; plan_hash: string };
        items?: Array<{ item_uid: string; seq_no: number; resource_uid: string }>;
      };
      const planUid = createdPlanJson.plan.plan_uid;
      expect(planUid).toMatch(/^pln-/);

      // Resolve server-assigned item UIDs if the backend generated fresh pit-* UIDs
      const itemsFetchRes = await page.request.get(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans/${planUid}/items?page=1&limit=10`,
      );
      expect(itemsFetchRes.status(), await itemsFetchRes.text()).toBe(200);
      const allItems = (
        (await itemsFetchRes.json()) as {
          items: Array<{ item_uid: string; seq_no: number; resource_uid: string }>;
        }
      ).items;
      expect(allItems.length).toBe(3);
      const item1Uid = allItems.find((i) => i.resource_uid === rec1.record_uid)?.item_uid ?? allItems[0]!.item_uid;

      // 2. Navigate to project page with ?plan=<plan_uid> (or open via AI sidebar fallback)
      await page.goto(`${BASE}/projects/${projectUid}?plan=${encodeURIComponent(planUid)}`);
      await expect(page.getByTestId("topbar-ai-btn")).toBeVisible({ timeout: 15000 });

      const drawer = page.getByTestId("ai-change-plan-drawer");
      if ((await drawer.count()) === 0) {
        await page.getByTestId("topbar-ai-btn").click();
        await expect(page.getByTestId("ai-sidebar")).toBeVisible({ timeout: 15000 });
        const openPlanBtn = page.getByTestId("ai-open-plan-btn");
        if ((await openPlanBtn.count()) > 0) {
          await openPlanBtn.click();
        }
        await expect(drawer).toBeVisible({ timeout: 15000 });
        if ((await page.getByTestId("plan-meta").count()) === 0) {
          await page.getByTestId("plan-uid-input").fill(planUid);
          await page.getByTestId("plan-load-btn").click();
        }
      }

      // Verify bound metadata & initial recalculated impact (total = 70) in zh-CN
      await expect(page.getByTestId("plan-meta")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("plan-meta-title")).toContainText(planTitle);
      await expect(page.getByTestId("plan-meta-project")).toContainText(projectUid);
      await expect(page.getByTestId("plan-meta-initiator")).not.toBeEmpty();
      await expect(page.getByTestId("plan-meta-executor")).not.toBeEmpty();
      await expect(page.getByTestId("plan-meta-hash")).toContainText(createdPlanJson.plan.plan_hash);
      await expect(page.getByTestId("plan-meta-expires")).not.toBeEmpty();
      await expect(page.getByTestId("plan-meta-input-versions")).not.toBeEmpty();
      await expect(page.getByTestId("plan-meta-target-versions")).not.toBeEmpty();

      await expect(page.getByTestId("plan-impact")).toBeVisible();
      await expect(page.getByTestId("plan-impact-active")).toHaveText("3");
      await expect(page.getByTestId("plan-impact-canceled")).toHaveText("0");
      await expect(page.getByTestId("plan-impact-broken")).toHaveText("0");
      await expect(page.getByTestId("plan-impact-amount")).toContainText("70");
      await expect(page.getByTestId("plan-submit-btn")).toBeEnabled();

      // Run axe-core in zh-CN
      await runAxe(page);

      // 3. Verify pagination (limit=2 spans page 1 -> page 2) and diff filtering
      await expect(page.getByTestId("plan-items-list").locator("tbody tr")).toHaveCount(2);
      await expect(page.getByTestId("plan-page-info")).toContainText("1 / 2");
      await expect(page.getByTestId("plan-page-prev")).toBeDisabled();
      await expect(page.getByTestId("plan-page-next")).toBeEnabled();

      const page2P = page.waitForResponse(
        (r) => r.url().includes(`/ai/change-plans/${planUid}/items`) && r.url().includes("page=2"),
      );
      await page.getByTestId("plan-page-next").click();
      expect((await page2P).status()).toBe(200);
      await expect(page.getByTestId("plan-items-list").locator("tbody tr")).toHaveCount(1);
      await expect(page.getByTestId("plan-page-info")).toContainText("2 / 2");
      await expect(page.getByTestId("plan-page-next")).toBeDisabled();
      await expect(page.getByTestId("plan-page-prev")).toBeEnabled();

      const page1P = page.waitForResponse(
        (r) => r.url().includes(`/ai/change-plans/${planUid}/items`) && r.url().includes("page=1"),
      );
      await page.getByTestId("plan-page-prev").click();
      expect((await page1P).status()).toBe(200);
      await expect(page.getByTestId("plan-items-list").locator("tbody tr")).toHaveCount(2);

      // Filter by keyword (Device 3 UID)
      const filterQP = page.waitForResponse(
        (r) =>
          r.url().includes(`/ai/change-plans/${planUid}/items`) &&
          r.url().includes(encodeURIComponent(rec3.record_uid)),
      );
      await page.getByTestId("plan-filter-q").fill(rec3.record_uid);
      expect((await filterQP).status()).toBe(200);
      await expect(page.getByTestId("plan-items-list").locator("tbody tr")).toHaveCount(1);
      await expect(page.getByTestId("plan-items-list")).toContainText(rec3.record_uid);

      // Clear keyword filter
      const clearQP = page.waitForResponse(
        (r) => r.url().includes(`/ai/change-plans/${planUid}/items`) && r.url().includes("q=&"),
      );
      await page.getByTestId("plan-filter-q").fill("");
      expect((await clearQP).status()).toBe(200);
      await expect(page.getByTestId("plan-items-list").locator("tbody tr")).toHaveCount(2);

      // Filter by status = active, then back to all
      const filterStatusP = page.waitForResponse(
        (r) => r.url().includes(`/ai/change-plans/${planUid}/items`) && r.url().includes("status=active"),
      );
      await page.getByTestId("plan-filter-status").selectOption("active");
      expect((await filterStatusP).status()).toBe(200);
      await expect(page.getByTestId("plan-items-list").locator("tbody tr")).toHaveCount(2);

      const resetStatusP = page.waitForResponse(
        (r) => r.url().includes(`/ai/change-plans/${planUid}/items`) && r.url().includes("status=&"),
      );
      await page.getByTestId("plan-filter-status").selectOption("");
      expect((await resetStatusP).status()).toBe(200);

      // Filter by resource_kind = table_record, then back to all
      const filterKindP = page.waitForResponse(
        (r) =>
          r.url().includes(`/ai/change-plans/${planUid}/items`) &&
          r.url().includes("resource_kind=table_record"),
      );
      await page.getByTestId("plan-filter-kind").selectOption("table_record");
      expect((await filterKindP).status()).toBe(200);
      await expect(page.getByTestId("plan-items-list").locator("tbody tr")).toHaveCount(2);

      const resetKindP = page.waitForResponse(
        (r) =>
          r.url().includes(`/ai/change-plans/${planUid}/items`) &&
          r.url().includes("resource_kind=&"),
      );
      await page.getByTestId("plan-filter-kind").selectOption("");
      expect((await resetKindP).status()).toBe(200);

      // 4. Cancel Item 1 (dependency parent) -> broken dependency warning, total recalculates, Submit disabled!
      const cancelItem1P = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planUid}/items`) && r.request().method() === "PATCH",
      );
      await page.getByTestId(`plan-toggle-${item1Uid}`).click();
      expect((await cancelItem1P).status()).toBe(200);

      await expect(page.getByTestId("plan-invalid-warning")).toBeVisible();
      await expect(page.getByTestId("plan-impact-canceled")).not.toHaveText("0");
      await expect(page.getByTestId("plan-impact-broken")).not.toHaveText("0");
      await expect(page.getByTestId("plan-impact-amount")).not.toContainText("70");
      await expect(page.getByTestId("plan-submit-btn")).toBeDisabled();

      // Restore Item 1 -> broken dependencies return to 0, total returns to 70, Submit re-enabled
      const restoreItem1P = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planUid}/items`) && r.request().method() === "PATCH",
      );
      await page.getByTestId(`plan-toggle-${item1Uid}`).click();
      expect((await restoreItem1P).status()).toBe(200);

      await expect(page.getByTestId("plan-impact-broken")).toHaveText("0");
      await expect(page.getByTestId("plan-impact-canceled")).toHaveText("0");
      await expect(page.getByTestId("plan-impact-amount")).toContainText("70");
      await expect(page.getByTestId("plan-submit-btn")).toBeEnabled();

      // 5. Mutate Device 3 record behind the scenes ($40 -> $45) via REST API
      const mutateRec3Res = await page.request.patch(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records/${rec3.record_uid}`,
        {
          data: {
            values: {
              [nameFieldUid]: "乙方设备C",
              [amountFieldUid]: "45",
            },
            expected_version: rec3.version,
          },
          headers,
        },
      );
      expect(mutateRec3Res.status(), await mutateRec3Res.text()).toBe(200);

      // Click Submit -> 409 conflict triggers Conflict Banner with Reload / Keep Copy / Re-preview
      const conflictSubmitP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planUid}/submit-for-approval`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-submit-btn").click();
      expect((await conflictSubmitP).status()).toBe(409);

      const conflictBanner = page.getByTestId("plan-conflict-banner");
      await expect(conflictBanner).toBeVisible({ timeout: 10000 });
      await expect(conflictBanner).toContainText(rec3.record_uid);
      await expect(page.getByTestId("plan-reload-btn")).toBeVisible();
      await expect(page.getByTestId("plan-keep-copy-btn")).toBeVisible();
      await expect(page.getByTestId("plan-repreview-btn")).toBeVisible();
      await expect(page.getByTestId("plan-submit-btn")).toBeDisabled();

      // Test Keep Copy (non-destructive local snapshot)
      await page.getByTestId("plan-keep-copy-btn").click();
      await expect(page.getByTestId("plan-keep-copy-notice")).toBeVisible();

      // Click Re-preview -> total recalculates from 70 to 75 and conflict resolves
      const repreviewP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planUid}/repreview`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-repreview-btn").click();
      expect((await repreviewP).status()).toBe(200);

      await expect(conflictBanner).toHaveCount(0);
      await expect(page.getByTestId("plan-impact-amount")).toContainText("75");
      await expect(page.getByTestId("plan-submit-btn")).toBeEnabled();

      // 6. Test Export Diff CSV (format=csv&locale=zh-CN)
      const exportP = page.waitForResponse(
        (r) =>
          r.url().includes(`/ai/change-plans/${planUid}/export`) &&
          r.url().includes("format=csv") &&
          r.url().includes("locale=zh-CN"),
      );
      await page.getByTestId("plan-export-btn").click();
      const exportResp = await exportP;
      expect(exportResp.status()).toBe(200);
      const csvText = await exportResp.text();
      expect(csvText.length).toBeGreaterThan(20);
      expect(csvText).toContain(rec1.record_uid);
      await expect(page.getByTestId("plan-export-status")).toBeVisible();

      // 7. Switch UI language zh-CN -> en, verify labels translate & business values stay verbatim, axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(drawer).toContainText("Change Plan Preview");
      await expect(page.getByTestId("plan-meta")).toContainText("Bound Metadata");
      await expect(page.getByTestId("plan-impact")).toContainText("Recalculated Impact");
      await expect(page.getByTestId("plan-export-btn")).toHaveText("Export Diff CSV");
      await expect(page.getByTestId("plan-submit-btn")).toHaveText("Submit for Approval");
      // User business title and device data remain verbatim
      await expect(page.getByTestId("plan-meta-title")).toContainText(planTitle);
      await expect(page.getByTestId("plan-items-list")).toContainText("甲方设备A");

      await runAxe(page);

      // Submit for approval after re-preview (200 OK; still does NOT mutate business table records!)
      const submitOkP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planUid}/submit-for-approval`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-submit-btn").click();
      expect((await submitOkP).status()).toBe(200);
      await expect(page.getByTestId("plan-status-notice")).toBeVisible();

      // 8. Assert business table record values were NEVER modified by preview/repreview/submit-for-approval
      const recordsAfterRes = await page.request.get(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
      );
      expect(recordsAfterRes.status(), await recordsAfterRes.text()).toBe(200);
      const recordsAfter = (
        (await recordsAfterRes.json()) as { records: TableRecordResp[] }
      ).records;
      expect(recordsAfter.length).toBe(3);

      const after1 = recordsAfter.find((r) => r.record_uid === rec1.record_uid);
      const after2 = recordsAfter.find((r) => r.record_uid === rec2.record_uid);
      const after3 = recordsAfter.find((r) => r.record_uid === rec3.record_uid);

      expect(after1).toBeDefined();
      expect(after2).toBeDefined();
      expect(after3).toBeDefined();
      expect(after1!.values[nameFieldUid]).toBe("甲方设备A");
      expect(numericValue(after1!.values[amountFieldUid])).toBe(10);
      expect(after1!.version).toBe(rec1.version);

      expect(after2!.values[nameFieldUid]).toBe("甲方设备B");
      expect(numericValue(after2!.values[amountFieldUid])).toBe(20);
      expect(after2!.version).toBe(rec2.version);

      expect(after3!.values[nameFieldUid]).toBe("乙方设备C");
      expect(numericValue(after3!.values[amountFieldUid])).toBe(45);
      expect(after3!.version).toBe(rec3.version + 1);
    } finally {
      await ctx.close();
    }
  });
});
