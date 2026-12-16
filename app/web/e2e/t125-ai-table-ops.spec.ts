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

test.describe("T125 AI Conditional Query, Engine Aggregates, Frozen Batch Update, Manual Protection & Retry", () => {
  test("verifies per-currency engine aggregates, frozen targets with post-preview insert, manual-value protection, partial failure errors.csv + retry-failed-only, bilingual zh-CN/en & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const adminPage = await adminCtx.newPage();
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin ONLY to provision an isolated per-spec user & project (zero parallel locale races)
      const st0 = await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await adminPage.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T125 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin125", "admin124", "admin123"]) {
        const res = await adminPage.request.post(`${BASE}/api/v1/auth/login`, {
          data: { identifier: candidate, password: "AdminPassword123!" },
          headers: { origin },
        });
        if (res.status() === 200) {
          loggedIn = true;
          break;
        }
      }
      expect(loggedIn).toBe(true);

      const adminStatus = (await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const adminHeaders = { origin, "X-CSRF-Token": String(adminStatus.csrf_token ?? "") };

      const suf = Date.now().toString().slice(-5);
      const specUser = `e2e125_${suf}`;
      const createUserRes = await adminPage.request.post(`${BASE}/api/v1/auth/admin/users`, {
        data: {
          username: specUser,
          password: "SpecPassword123!",
        },
        headers: adminHeaders,
      });
      expect(createUserRes.status(), await createUserRes.text()).toBe(201);
      const createdUserBody = (await createUserRes.json()) as {
        user_uid?: string;
        user?: { user_uid?: string };
      };
      const specUserUid = createdUserBody.user_uid ?? createdUserBody.user?.user_uid ?? "";
      expect(specUserUid).toBeTruthy();

      const projRes = await adminPage.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T125TableOpsProj-${suf}`,
          description: "T125 AI conditional query, currency aggregates & batch update",
          timezone: "Asia/Shanghai",
        },
        headers: adminHeaders,
      });
      expect(projRes.status(), await projRes.text()).toBe(201);
      const projectUid = (
        (await projRes.json()) as { project: { project_uid: string } }
      ).project.project_uid;

      const addMemberRes = await adminPage.request.post(
        `${BASE}/api/v1/projects/${projectUid}/members`,
        {
          data: {
            subject_uid: specUserUid,
            subject_kind: "human",
            role: "project_admin",
          },
          headers: adminHeaders,
        },
      );
      expect([200, 201]).toContain(addMemberRes.status());

      // Login as specUser, clear must_change_password, re-login, set zh-CN
      const userLoginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword123!" },
        headers: { origin },
      });
      expect(userLoginRes.status(), await userLoginRes.text()).toBe(200);
      const initStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const pwRes = await page.request.post(`${BASE}/api/v1/auth/password/change`, {
        data: {
          current_password: "SpecPassword123!",
          new_password: "SpecPassword456!",
        },
        headers: { origin, "X-CSRF-Token": String(initStatus.csrf_token ?? "") },
      });
      expect(pwRes.status(), await pwRes.text()).toBe(200);

      const reloginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: specUser, password: "SpecPassword456!" },
        headers: { origin },
      });
      expect(reloginRes.status(), await reloginRes.text()).toBe(200);
      const userStatus = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
      };
      const headers = { origin, "X-CSRF-Token": String(userStatus.csrf_token ?? "") };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // 2. Create table with text, status, multi-currency fee, and integer quantity
      const tableRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: `资产运维表-${suf}`,
          description: "T125 multi-currency & batch ops table",
          fields: [
            { name: "名称", field_type: "text", is_primary: true },
            { name: "状态", field_type: "text" },
            {
              name: "月费",
              field_type: "currency",
              config: { default_currency: "USD", scale: 2, rounding: "half_up" },
            },
            { name: "数量", field_type: "integer" },
          ],
        },
        headers,
      });
      expect(tableRes.status(), await tableRes.text()).toBe(201);
      const tableJson = (await tableRes.json()) as {
        table: { table_uid: string; fields: TableFieldResp[] };
      };
      const tableUid = tableJson.table.table_uid;
      const nameFid = tableJson.table.fields.find((f) => f.name === "名称")!.field_uid;
      const statusFid = tableJson.table.fields.find((f) => f.name === "状态")!.field_uid;
      const feeFid = tableJson.table.fields.find((f) => f.name === "月费")!.field_uid;
      const qtyFid = tableJson.table.fields.find((f) => f.name === "数量")!.field_uid;

      async function createRow(
        name: string,
        status: string,
        amount: string,
        currency: string,
        qty: number,
      ): Promise<TableRecordResp> {
        const res = await page.request.post(
          `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
          {
            data: {
              values: {
                [nameFid]: name,
                [statusFid]: status,
                [feeFid]: { amount, currency },
                [qtyFid]: qty,
              },
            },
            headers,
          },
        );
        expect(res.status(), await res.text()).toBe(201);
        return ((await res.json()) as { record: TableRecordResp }).record;
      }

      async function fetchRecordsMap(): Promise<Map<string, TableRecordResp>> {
        const res = await page.request.get(
          `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records?limit=100`,
        );
        expect(res.status(), await res.text()).toBe(200);
        const body = (await res.json()) as { records: TableRecordResp[] };
        return new Map(body.records.map((r) => [r.record_uid, r]));
      }

      const r1 = await createRow("Server-A", "draft", "100.00", "USD", 2);
      const r2 = await createRow("Server-B", "draft", "250.00", "CNY", 3);
      const r3 = await createRow("Server-C", "draft", "50.00", "USD", 4);
      const r4 = await createRow("Server-D", "active", "10.00", "USD", 1);

      // Human-edit R3's 状态 field so tbl_record_field_origins marks (R3, statusFid) as 'manual'
      const manualEditRes = await page.request.patch(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records/${r3.record_uid}`,
        {
          data: {
            values: { [statusFid]: "manual_locked" },
            expected_version: r3.version,
          },
          headers,
        },
      );
      expect(manualEditRes.status(), await manualEditRes.text()).toBe(200);

      // 3. Open TablesWorkspace UI -> open AI Query & Batch Update panel
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId("ai-table-ops-open-btn")).toBeVisible();
      await page.getByTestId("ai-table-ops-open-btn").click();
      await expect(page.getByTestId("ai-table-ops-panel")).toBeVisible();

      // 4. Deterministic Engine Query & Per-Currency Aggregation (USD 160.00, CNY 250.00, NEVER mixed)
      await page.getByTestId("ai-ops-run-query-btn").click();
      await expect(page.getByTestId("ai-ops-engine-badge")).toBeVisible();
      await expect(page.getByTestId("ai-ops-matched-count")).toContainText("4");
      await expect(page.getByTestId(`ai-ops-currency-sum-${feeFid}-USD`)).toContainText("160.00");
      await expect(page.getByTestId(`ai-ops-currency-sum-${feeFid}-CNY`)).toContainText("250.00");
      await expect(page.getByTestId(`ai-ops-mixed-${feeFid}`)).toBeVisible();

      // 5. Frozen Target Batch Update Preview + Post-Preview New Row + Manual-Value Protection
      await expect(page.getByTestId("ai-ops-scope-select")).toContainText("4");
      await page.getByTestId("ai-ops-scope-select").selectOption("current_page");
      await page.getByTestId("ai-ops-field-select").selectOption(statusFid);
      await page.getByTestId("ai-ops-value-input").fill("published");
      await expect(page.getByTestId("ai-ops-protect-manual-checkbox")).toBeChecked();
      await page.getByTestId("ai-ops-preview-btn").click();

      await expect(page.getByTestId("ai-ops-batch-card")).toBeVisible();
      await expect(page.getByTestId("ai-ops-frozen-count")).toContainText("4");
      await expect(page.getByTestId(`ai-ops-manual-badge-${r3.record_uid}`)).toBeVisible();

      // Zero writes during preview
      const beforeCommitMap = await fetchRecordsMap();
      expect(beforeCommitMap.get(r1.record_uid)?.values[statusFid]).toBe("draft");

      // Insert a brand-new matching row R5 AFTER preview and BEFORE commit!
      const r5 = await createRow("Server-E-Late", "draft", "90.00", "USD", 5);

      // Commit frozen batch
      await page.getByTestId("ai-ops-commit-btn").click();
      await expect(page.getByTestId("ai-ops-count-succeeded")).toContainText("3");
      await expect(page.getByTestId("ai-ops-count-manual")).toContainText("1");
      await expect(page.getByTestId("ai-ops-count-failed")).toContainText("0");
      await expect(page.getByTestId(`ai-ops-row-status-${r3.record_uid}`)).toContainText("手工值保护");

      // Verify live DB state: R1/R2/R4 updated, R3 manual value preserved, late R5 untouched!
      const afterCommitMap = await fetchRecordsMap();
      expect(afterCommitMap.get(r1.record_uid)?.values[statusFid]).toBe("published");
      expect(afterCommitMap.get(r2.record_uid)?.values[statusFid]).toBe("published");
      expect(afterCommitMap.get(r4.record_uid)?.values[statusFid]).toBe("published");
      expect(afterCommitMap.get(r3.record_uid)?.values[statusFid]).toBe("manual_locked");
      expect(afterCommitMap.get(r5.record_uid)?.values[statusFid]).toBe("draft");
      expect(afterCommitMap.get(r5.record_uid)?.version).toBe(1);

      // 6. Partial failure (version conflict on R2) -> errors.csv export -> retry-failed-only
      await page.getByTestId("ai-ops-scope-select").selectOption("all_filtered");
      await page.getByTestId("ai-ops-field-select").selectOption(qtyFid);
      await page.getByTestId("ai-ops-value-input").fill("99");
      await page.getByTestId("ai-ops-preview-btn").click();
      await expect(page.getByTestId("ai-ops-frozen-count")).toContainText("5");

      // Capture batch_uid from badge
      const batchUid2 = (await page.getByTestId("ai-ops-batch-uid").textContent())?.trim() ?? "";
      expect(batchUid2).toBeTruthy();

      // Bump R2 version externally with a formula-like name to trigger conflict on R2 only
      const r2Now = afterCommitMap.get(r2.record_uid)!;
      const bumpR2Res = await page.request.patch(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records/${r2.record_uid}`,
        {
          data: {
            values: { [nameFid]: "=CMD|' /C calc'!A0" },
            expected_version: r2Now.version,
          },
          headers,
        },
      );
      expect(bumpR2Res.status(), await bumpR2Res.text()).toBe(200);

      // Commit -> R1,R3,R4,R5 succeed; R2 fails on VERSION_CONFLICT
      await page.getByTestId("ai-ops-commit-btn").click();
      await expect(page.getByTestId("ai-ops-count-succeeded")).toContainText("4");
      await expect(page.getByTestId("ai-ops-count-failed")).toContainText("1");
      await expect(page.getByTestId(`ai-ops-row-status-${r2.record_uid}`)).toContainText("失败");
      await expect(page.getByTestId("ai-ops-retry-failed-btn")).toBeVisible();
      await expect(page.getByTestId("ai-ops-download-csv-btn")).toBeVisible();

      // Record R1's version BEFORE retry to prove succeeded rows are NEVER re-executed!
      const beforeRetryMap = await fetchRecordsMap();
      const r1VerBeforeRetry = beforeRetryMap.get(r1.record_uid)!.version;
      expect(Number(beforeRetryMap.get(r1.record_uid)?.values[qtyFid])).toBe(99);

      // Verify errors.csv download via UI button and direct HTTP check
      await page.getByTestId("ai-ops-download-csv-btn").click();
      await expect(page.getByTestId("ai-ops-csv-downloaded")).toBeVisible();
      const csvRes = await page.request.get(
        `${BASE}/api/v1/projects/${projectUid}/ai/tables/${tableUid}/batch-update/${batchUid2}/errors.csv`,
      );
      expect(csvRes.status()).toBe(200);
      expect(csvRes.headers()["content-type"] ?? "").toContain("text/csv");
      const csvBody = await csvRes.text();
      expect(csvBody).toContain(r2.record_uid);
      expect(csvBody).not.toContain(r1.record_uid);

      // Retry failed rows ONLY with version refresh
      await page.getByTestId("ai-ops-refresh-versions-checkbox").check();
      await page.getByTestId("ai-ops-retry-failed-btn").click();
      await expect(page.getByTestId("ai-ops-count-succeeded")).toContainText("5");
      await expect(page.getByTestId("ai-ops-count-failed")).toContainText("0");
      await expect(page.getByTestId(`ai-ops-row-status-${r2.record_uid}`)).toContainText("已成功");

      const afterRetryMap = await fetchRecordsMap();
      expect(Number(afterRetryMap.get(r2.record_uid)?.values[qtyFid])).toBe(99);
      expect(afterRetryMap.get(r1.record_uid)?.version).toBe(r1VerBeforeRetry);

      // 7. Accessibility audit in zh-CN desktop (1280x900)
      await runAxe(page);

      // 8. Switch specUser to English, verify bilingual UI & axe 0 violations (desktop + 390x844 narrow)
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers,
      });
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId("ai-table-ops-open-btn")).toContainText("AI Query & Batch Update");
      await page.getByTestId("ai-table-ops-open-btn").click();
      await expect(page.getByTestId("ai-table-ops-panel")).toContainText(
        "AI Conditional Query, Engine Aggregates & Batch Update",
      );
      await page.getByTestId("ai-ops-run-query-btn").click();
      await expect(page.getByTestId("ai-ops-engine-badge")).toContainText("Computed by Calc Engine");

      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await runAxe(page);
    } finally {
      await ctx.close();
      await adminCtx.close();
    }
  });
});
