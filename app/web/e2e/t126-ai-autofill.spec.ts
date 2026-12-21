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

test.describe("T126 AI Auto-Fill Column (ai_fill), Dedup, Manual Protection, Type Validation, Quota & Bilingual a11y", () => {
  test("verifies self-loop block, config+run, manual override protection, zero-call dedup, per-cell regenerate, wrong output type rejection, 429 quota block, zh-CN/en & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const adminCtx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const adminPage = await adminCtx.newPage();
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap admin ONLY to provision an isolated per-spec user & project
      const st0 = await (await adminPage.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await adminPage.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T126 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of ["admin", "admin126", "admin125", "admin124"]) {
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
      const specUser = `e2e126_${suf}`;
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
          name: `T126AutofillProj-${suf}`,
          description: "T126 AI auto-fill column tests",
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

      // 2. Create table with primary text + two ai_fill columns
      const tableRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
        data: {
          name: `工单自动填充表-${suf}`,
          description: "T126 ai_fill column table",
          fields: [
            { name: "标题", field_type: "text", is_primary: true },
            { name: "AI摘要", field_type: "ai_fill" },
            { name: "AI评分", field_type: "ai_fill" },
          ],
        },
        headers,
      });
      expect(tableRes.status(), await tableRes.text()).toBe(201);
      const tableJson = (await tableRes.json()) as {
        table: { table_uid: string; fields: TableFieldResp[] };
      };
      const tableUid = tableJson.table.table_uid;
      const titleFid = tableJson.table.fields.find((f) => f.name === "标题")!.field_uid;
      const summaryFid = tableJson.table.fields.find((f) => f.name === "AI摘要")!.field_uid;
      const scoreFid = tableJson.table.fields.find((f) => f.name === "AI评分")!.field_uid;

      async function createTicket(title: string): Promise<TableRecordResp> {
        const res = await page.request.post(
          `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
          {
            data: { values: { [titleFid]: title } },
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

      const r1 = await createTicket("数据库慢查询排查");
      const r2 = await createTicket("SSL证书到期预警");
      const r3 = await createTicket("异地备份校验失败");

      // Human-edit R2's AI摘要 cell so tbl_record_field_origins records origin = 'manual'
      const manualRes = await page.request.patch(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records/${r2.record_uid}`,
        {
          data: {
            values: { [summaryFid]: "人工定稿摘要" },
            expected_version: r2.version,
          },
          headers,
        },
      );
      expect(manualRes.status(), await manualRes.text()).toBe(200);

      // 3. Self-loop prevention: field_uid inside input_field_uids MUST be rejected 400 SELF_LOOP_FORBIDDEN
      const selfLoopRes = await page.request.put(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields/${summaryFid}/autofill`,
        {
          data: {
            input_field_uids: [summaryFid],
            prompt_template: "自循环测试",
            output_type: "text",
          },
          headers,
        },
      );
      expect(selfLoopRes.status(), await selfLoopRes.text()).toBe(400);
      const selfLoopBody = (await selfLoopRes.json()) as {
        code?: string;
        error?: { code?: string };
      };
      expect(selfLoopBody.code ?? selfLoopBody.error?.code).toBe("SELF_LOOP_FORBIDDEN");

      // 4. Open TablesWorkspace UI -> open AI Auto-Fill panel -> configure & run AI摘要
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId("ai-autofill-open-btn")).toBeVisible();
      await page.getByTestId("ai-autofill-open-btn").click();
      await expect(page.getByTestId("ai-autofill-panel")).toBeVisible();

      await page.getByTestId("ai-autofill-field-select").selectOption(summaryFid);
      const titleCheckbox = page.getByTestId(`ai-autofill-input-${titleFid}`);
      if (!(await titleCheckbox.isChecked())) {
        await titleCheckbox.check();
      }
      await page.getByTestId("ai-autofill-model-input").fill("nookrel-summary-v1");
      await page.getByTestId("ai-autofill-output-type-select").selectOption("text");
      await page.getByTestId("ai-autofill-overwrite-select").selectOption("empty_only");
      await page.getByTestId("ai-autofill-daily-limit-input").fill("5");
      await page.getByTestId("ai-autofill-prompt-input").fill("提炼工单标题一句话摘要");
      await expect(page.getByTestId("ai-autofill-protect-manual-checkbox")).toBeChecked();
      await page.getByTestId("ai-autofill-save-btn").click();
      await expect(page.getByTestId("ai-autofill-notice")).toBeVisible();

      // Run manual auto-fill -> R1 & R3 succeed (2 model calls), R2 skipped_manual (human override preserved!)
      await page.getByTestId("ai-autofill-run-btn").click();
      await expect(page.getByTestId("ai-autofill-calls-count")).toContainText("2");
      await expect(page.getByTestId("ai-autofill-succeeded-count")).toContainText("2");
      await expect(page.getByTestId("ai-autofill-manual-count")).toContainText("1");
      await expect(page.getByTestId(`ai-autofill-cell-status-${r1.record_uid}`)).toContainText("已生成");
      await expect(page.getByTestId(`ai-autofill-cell-status-${r2.record_uid}`)).toContainText("手工值保护");
      await expect(page.getByTestId(`ai-autofill-cell-model-${r1.record_uid}`)).toContainText("nookrel-summary-v1");

      const afterFirstRun = await fetchRecordsMap();
      expect(afterFirstRun.get(r2.record_uid)?.values[summaryFid]).toBe("人工定稿摘要");
      expect(String(afterFirstRun.get(r1.record_uid)?.values[summaryFid] ?? "").length).toBeGreaterThan(0);
      expect(String(afterFirstRun.get(r3.record_uid)?.values[summaryFid] ?? "").length).toBeGreaterThan(0);

      // 5. Repeat run with unchanged inputs -> ZERO repeat model calls (dedup / non-empty / manual skip)
      await page.getByTestId("ai-autofill-run-btn").click();
      await expect(page.getByTestId("ai-autofill-calls-count")).toContainText("0");

      // 6. Per-cell Regenerate on R1 -> executes cleanly (1 call), R2 manual value stays untouched
      await page.getByTestId(`ai-autofill-regen-btn-${r1.record_uid}`).click();
      await expect(page.getByTestId("ai-autofill-calls-count")).toContainText("1");
      await expect(page.getByTestId("ai-autofill-succeeded-count")).toContainText("1");
      const afterRegen = await fetchRecordsMap();
      expect(afterRegen.get(r2.record_uid)?.values[summaryFid]).toBe("人工定稿摘要");

      // 7. Wrong output type rejected without writing + recorded as failed with failure_reason
      const scoreCfgRes = await page.request.put(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields/${scoreFid}/autofill`,
        {
          data: {
            input_field_uids: [titleFid],
            model_id: "nookrel-scorer-v1",
            prompt_template: "输出1到10的整数紧急度评分",
            output_type: "integer",
            output_constraints: { min: 100, max: 200 },
            overwrite_scope: "empty_only",
            protect_manual_values: true,
            daily_call_limit: 5,
            monthly_call_limit: 50,
          },
          headers,
        },
      );
      expect(scoreCfgRes.status(), await scoreCfgRes.text()).toBe(200);

      const badTypeRunRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields/${scoreFid}/autofill/run`,
        {
          data: {
            record_uids: [r1.record_uid],
            mode: "manual",
            confirmed: true,
          },
          headers,
        },
      );
      expect(badTypeRunRes.status(), await badTypeRunRes.text()).toBe(200);
      const badTypeBody = (await badTypeRunRes.json()) as {
        run: { failed_count: number; succeeded_count: number };
      };
      expect(badTypeBody.run.failed_count).toBe(1);
      expect(badTypeBody.run.succeeded_count).toBe(0);

      // Verify wrong type was NEVER written to tbl_records
      const afterBadType = await fetchRecordsMap();
      expect(afterBadType.get(r1.record_uid)?.values[scoreFid] ?? null).toBeNull();

      // Switch to AI评分 in UI and verify failed state + failure reason visible
      await page.getByTestId("ai-autofill-field-select").selectOption(scoreFid);
      await expect(page.getByTestId(`ai-autofill-cell-status-${r1.record_uid}`)).toContainText("失败");
      const failText = (await page.getByTestId(`ai-autofill-cell-failure-${r1.record_uid}`).textContent())?.trim() ?? "";
      expect(failText.length).toBeGreaterThan(0);

      // 8. Over-quota block (429 AUTOFILL_QUOTA_EXCEEDED) with zero model call
      await page.getByTestId("ai-autofill-daily-limit-input").fill("0");
      await page.getByTestId("ai-autofill-save-btn").click();
      await expect(page.getByTestId("ai-autofill-notice")).toBeVisible();
      await page.getByTestId("ai-autofill-run-btn").click();
      await expect(page.getByTestId("ai-autofill-error")).toContainText("额度上限");

      // 9. Accessibility audit in zh-CN desktop (1280x900)
      await runAxe(page);

      // 10. Switch specUser to English, verify bilingual UI & axe 0 violations (desktop + 390x844 narrow)
      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "en" },
        headers,
      });
      await page.goto(`${BASE}/projects/${projectUid}/tables`);
      await expect(page.getByTestId("ai-autofill-open-btn")).toContainText("AI Auto-Fill Column");
      await page.getByTestId("ai-autofill-open-btn").click();
      await expect(page.getByTestId("ai-autofill-panel")).toContainText(
        "AI Auto-Fill Column Config, Execution & Cell Metadata",
      );
      await expect(page.getByTestId("ai-autofill-run-btn")).toContainText("Run Auto-Fill");
      await expect(page.getByTestId(`ai-autofill-regen-btn-${r1.record_uid}`)).toContainText("Regenerate");

      await runAxe(page);

      await page.setViewportSize({ width: 390, height: 844 });
      await runAxe(page);
    } finally {
      await ctx.close();
      await adminCtx.close();
    }
  });
});
