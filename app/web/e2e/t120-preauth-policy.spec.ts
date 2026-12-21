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

test.describe("T120 AI Pre-Authorization, 4-Level Policy Adjudication, Split-Request Limits & Bilingual a11y", () => {
  test("verifies create/revoke low-risk preauth, default_preview -> preauth -> split-request cap -> unset overwrite cap -> high-risk manual -> forbidden, plan policy badge, bilingual & axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await ctx.newPage();

    try {
      // 1. Bootstrap & login admin in zh-CN
      const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      if (!st0.initialized) {
        await page.request.post(`${BASE}/api/v1/auth/setup`, {
          data: {
            init_token: INIT_TOKEN,
            team_name: "Nookrel T120 Team",
            admin_username: "admin",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of [
        "admin",
        "admin120",
        "admin119",
        "admin118",
        "admin114",
        "admin111",
        "admin110",
        "admin106",
      ]) {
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

      const statusAfterLogin = (await (await page.request.get(`${BASE}/api/v1/auth/status`)).json()) as {
        csrf_token?: string;
        user?: { user_uid: string };
      };
      const csrfToken = String(statusAfterLogin.csrf_token ?? "");
      const adminUid = statusAfterLogin.user?.user_uid ?? "";
      expect(adminUid).toBeTruthy();
      const headers = { origin, "X-CSRF-Token": csrfToken };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // 2. Create project + sample table record to prove zero business writes
      const suf = Date.now().toString().slice(-5);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T120PolicyProj-${suf}`,
          description: "T120 policy adjudication project",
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
          name: "策略保护资产表",
          description: "T120 zero-write verification table",
          fields: [
            { name: "名称", field_type: "text", is_primary: true },
            { name: "金额", field_type: "decimal", config: { scale: 2, rounding: "half_up" } },
          ],
        },
        headers,
      });
      expect(tableRes.status(), await tableRes.text()).toBe(201);
      const tableJson = (await tableRes.json()) as {
        table: { table_uid: string; fields: TableFieldResp[] };
      };
      const tableUid = tableJson.table.table_uid;
      const nameFieldUid = tableJson.table.fields.find((f) => f.name === "名称")!.field_uid;
      const amountFieldUid = tableJson.table.fields.find((f) => f.name === "金额")!.field_uid;

      const recRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
        {
          data: { values: { [nameFieldUid]: "测试资产X", [amountFieldUid]: "100" } },
          headers,
        },
      );
      expect(recRes.status(), await recRes.text()).toBe(201);
      const rec = ((await recRes.json()) as { record: TableRecordResp }).record;

      // 3. Navigate to project home and open Project AI Settings -> lazy AiPreAuthPolicyPanel
      await page.goto(`${BASE}/projects/${projectUid}`);
      await expect(page.getByTestId("open-ai-config-btn")).toBeVisible({ timeout: 15000 });
      await page.getByTestId("open-ai-config-btn").click();

      const policyPanel = page.getByTestId("ai-preauth-policy-panel");
      await expect(policyPanel).toBeVisible({ timeout: 15000 });
      await expect(policyPanel).toContainText("低风险预授权与策略裁决");
      await expect(page.getByTestId("preauth-list-empty")).toBeVisible();
      await runAxe(page);

      // 4. Level 4 (Default Preview) when no pre-auth exists
      await page.getByTestId("policy-sim-subject").fill(adminUid);
      await page.getByTestId("policy-sim-action").selectOption("record_update");
      await page.getByTestId("policy-sim-item-count").fill("2");
      await page.getByTestId("policy-sim-overwrite-count").fill("0");
      const simL4P = page.waitForResponse(
        (r) => r.url().endsWith("/ai/policy/adjudicate") && r.request().method() === "POST",
      );
      await page.getByTestId("policy-sim-run-btn").click();
      expect((await simL4P).status()).toBe(200);
      await expect(page.getByTestId("policy-sim-decision")).toHaveAttribute(
        "data-decision",
        "default_preview",
      );

      // 5. Create low-risk pre-auth with UNSET max_overwrite_count (max_per_run=5, max_cumulative=8)
      await page.getByTestId("preauth-subject-uid").fill(adminUid);
      await page.getByTestId("preauth-max-per-run").fill("5");
      await page.getByTestId("preauth-max-cumulative").fill("8");
      await page.getByTestId("preauth-max-overwrite").fill("");
      await page.getByTestId("preauth-allow-autocomplete").check();

      const createPreP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/pre-authorizations") && r.request().method() === "POST",
      );
      await page.getByTestId("preauth-create-btn").click();
      const createPreResp = await createPreP;
      expect([200, 201]).toContain(createPreResp.status());
      const createPreJson = (await createPreResp.json()) as {
        pre_authorization?: { preauth_uid: string };
        preauth?: { preauth_uid: string };
      };
      const preauthUid =
        createPreJson.pre_authorization?.preauth_uid ?? createPreJson.preauth?.preauth_uid ?? "";
      expect(preauthUid).toMatch(/^prt-/);

      const preauthRow = page.getByTestId(`preauth-row-${preauthUid}`);
      await expect(preauthRow).toBeVisible({ timeout: 10000 });
      await expect(preauthRow).toContainText("未设上限（强制人工确认）");
      await expect(page.getByTestId(`preauth-status-${preauthUid}`)).toHaveAttribute(
        "data-preauth-status",
        "active",
      );

      // 6. Level 3 (Pre-Authorized) + Split-request cumulative limit enforcement (3 + 3 = 6 > 5)
      await page.getByTestId("policy-sim-run-key").fill(`split-${suf}`);
      await page.getByTestId("policy-sim-item-count").fill("3");
      await page.getByTestId("policy-sim-overwrite-count").fill("0");
      await page.getByTestId("policy-sim-reserve-usage").check();

      const simL3P = page.waitForResponse(
        (r) => r.url().endsWith("/ai/policy/adjudicate") && r.request().method() === "POST",
      );
      await page.getByTestId("policy-sim-run-btn").click();
      expect((await simL3P).status()).toBe(200);
      await expect(page.getByTestId("policy-sim-decision")).toHaveAttribute(
        "data-decision",
        "auto_commit_pre_authorized",
      );
      await expect(page.getByTestId("policy-sim-verification")).toContainText("需保留复核记录");

      // Second split request on same run_key pushes 3 + 3 = 6 > max_per_run (5) -> manual confirm!
      const simSplitP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/policy/adjudicate") && r.request().method() === "POST",
      );
      await page.getByTestId("policy-sim-run-btn").click();
      expect((await simSplitP).status()).toBe(200);
      await expect(page.getByTestId("policy-sim-decision")).toHaveAttribute(
        "data-decision",
        "per_action_manual_confirm",
      );

      // 7. Unset overwrite limit forces manual confirm on overwrite_count > 0 (R10/10.3#11b)
      await page.getByTestId("policy-sim-reserve-usage").uncheck();
      await page.getByTestId("policy-sim-run-key").fill(`ow-${suf}`);
      await page.getByTestId("policy-sim-item-count").fill("1");
      await page.getByTestId("policy-sim-overwrite-count").fill("1");
      const simOwP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/policy/adjudicate") && r.request().method() === "POST",
      );
      await page.getByTestId("policy-sim-run-btn").click();
      expect((await simOwP).status()).toBe(200);
      await expect(page.getByTestId("policy-sim-decision")).toHaveAttribute(
        "data-decision",
        "per_action_manual_confirm",
      );

      // 8. Level 2 High-Risk (delete) beats active pre-auth -> per_action_manual_confirm
      await page.getByTestId("policy-sim-action").selectOption("delete");
      await page.getByTestId("policy-sim-overwrite-count").fill("0");
      const simDelP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/policy/adjudicate") && r.request().method() === "POST",
      );
      await page.getByTestId("policy-sim-run-btn").click();
      expect((await simDelP).status()).toBe(200);
      await expect(page.getByTestId("policy-sim-decision")).toHaveAttribute(
        "data-decision",
        "per_action_manual_confirm",
      );

      // 9. Level 1 Forbidden beats all -> forbidden
      await page.getByTestId("policy-sim-action").selectOption("escalate_privileges");
      const simForbidP = page.waitForResponse(
        (r) => r.url().endsWith("/ai/policy/adjudicate") && r.request().method() === "POST",
      );
      await page.getByTestId("policy-sim-run-btn").click();
      expect((await simForbidP).status()).toBe(200);
      await expect(page.getByTestId("policy-sim-decision")).toHaveAttribute(
        "data-decision",
        "forbidden",
      );

      // Verify history table rendered with entries and axe 0 violations in zh-CN
      await expect(page.getByTestId("policy-history-table")).toBeVisible();
      await runAxe(page);

      // 10. Switch zh-CN -> en, verify labels translate, revoke pre-auth, verify axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(policyPanel).toContainText("Low-Risk Pre-Authorization & Policy Adjudication");
      await expect(page.getByTestId("policy-sim-decision")).toContainText("Forbidden");
      await expect(page.getByTestId(`preauth-revoke-${preauthUid}`)).toHaveText("Revoke");
      await runAxe(page);

      const revokeP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/pre-authorizations/${preauthUid}/revoke`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`preauth-revoke-${preauthUid}`).click();
      expect((await revokeP).status()).toBe(200);
      await expect(page.getByTestId(`preauth-status-${preauthUid}`)).toHaveAttribute(
        "data-preauth-status",
        "revoked",
      );
      await expect(page.getByTestId(`preauth-status-${preauthUid}`)).toHaveText("Revoked");

      // Narrow screen check (390x844) + axe 0 violations
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(policyPanel).toBeVisible();
      await runAxe(page);

      // 11. Verify Change Plan Drawer policy preview badge
      await page.setViewportSize({ width: 1280, height: 900 });
      const planRes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans`,
        {
          data: {
            title: `T120策略预览计划-${suf}`,
            channel: "builtin_ai",
            scope: { table_uid: tableUid, record_uids: [rec.record_uid] },
            expires_in_secs: 3600,
            items: [
              {
                item_key: `pit-t120-1-${suf}`,
                resource_kind: "table_record",
                resource_uid: rec.record_uid,
                action_kind: "update",
                risk_level: "low",
                depends_on_keys: [],
                before: { 名称: "测试资产X", 金额: "100" },
                after: { 名称: "测试资产X", 金额: "120" },
                amount_delta: 20,
                token_usage_estimate: 80,
              },
            ],
          },
          headers,
        },
      );
      expect([200, 201]).toContain(planRes.status());
      const planUid = ((await planRes.json()) as { plan: { plan_uid: string } }).plan.plan_uid;

      await page.goto(`${BASE}/projects/${projectUid}?plan=${encodeURIComponent(planUid)}`);
      await expect(page.getByTestId("ai-change-plan-drawer")).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("plan-policy-badge")).toBeVisible({ timeout: 10000 });
      await runAxe(page);

      // 12. Strict zero-business-writes verification
      const recordsAfterRes = await page.request.get(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
      );
      expect(recordsAfterRes.status(), await recordsAfterRes.text()).toBe(200);
      const recordsAfter = (
        (await recordsAfterRes.json()) as { records: TableRecordResp[] }
      ).records;
      expect(recordsAfter.length).toBe(1);
      expect(recordsAfter[0]!.record_uid).toBe(rec.record_uid);
      expect(recordsAfter[0]!.version).toBe(rec.version);
      expect(recordsAfter[0]!.values[nameFieldUid]).toBe("测试资产X");
    } finally {
      await ctx.close();
    }
  });
});
