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

test.describe("T119 AI Approval Engine, MineView Pending Approvals, Notifications, Conflict Re-preview & Bilingual a11y", () => {
  test("verifies submit -> notification -> MineView reject, deep-link -> source conflict ($70->$45->$75) -> repreview -> approve -> bilingual switch -> revoke, narrow screen & axe 0 violations", async ({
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
            team_name: "Nookrel T119 Team",
            admin_username: "admin119",
            admin_password: "AdminPassword123!",
          },
          headers: { origin },
        });
      }

      let loggedIn = false;
      for (const candidate of [
        "admin119",
        "admin118",
        "admin114",
        "admin111",
        "admin110",
        "admin106",
        "admin",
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

      const statusAfterLogin = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
      const csrfToken = String(statusAfterLogin.csrf_token ?? "");
      const headers = { origin, "X-CSRF-Token": csrfToken };

      await page.request.post(`${BASE}/api/v1/auth/locale`, {
        data: { locale: "zh-CN" },
        headers,
      });

      // 2. Create project + structured asset table with 3 device records ($10, $20, $40 => total $70)
      const suf = Date.now().toString().slice(-5);
      const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
        data: {
          name: `T119ApproveProj-${suf}`,
          description: "T119 approval engine project",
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
          description: "PRD 15.2 设备月费审批样例",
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
      const nameFieldUid = tableJson.table.fields.find((f) => f.name === "设备名称")!.field_uid;
      const amountFieldUid = tableJson.table.fields.find((f) => f.name === "月费")!.field_uid;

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

      async function createThreeItemPlan(title: string, tag: string): Promise<string> {
        const res = await page.request.post(
          `${BASE}/api/v1/projects/${projectUid}/ai/change-plans`,
          {
            data: {
              title,
              channel: "builtin_ai",
              scope: {
                table_uid: tableUid,
                amount_field_uid: amountFieldUid,
                record_uids: [rec1.record_uid, rec2.record_uid, rec3.record_uid],
              },
              expires_in_secs: 3600,
              items: [
                {
                  item_key: `pit-${tag}-1-${suf}`,
                  resource_kind: "table_record",
                  resource_uid: rec1.record_uid,
                  action_kind: "update",
                  risk_level: "low",
                  depends_on_keys: [],
                  before: { 设备名称: "甲方设备A", 月费: "10" },
                  after: { 设备名称: "甲方设备A", 月费: "10", 报告状态: "待续费核对" },
                  amount_delta: 10,
                  token_usage_estimate: 100,
                },
                {
                  item_key: `pit-${tag}-2-${suf}`,
                  resource_kind: "table_record",
                  resource_uid: rec2.record_uid,
                  action_kind: "update",
                  risk_level: "low",
                  depends_on_keys: [],
                  before: { 设备名称: "甲方设备B", 月费: "20" },
                  after: { 设备名称: "甲方设备B", 月费: "20", 报告状态: "待续费核对" },
                  amount_delta: 20,
                  token_usage_estimate: 100,
                },
                {
                  item_key: `pit-${tag}-3-${suf}`,
                  resource_kind: "table_record",
                  resource_uid: rec3.record_uid,
                  action_kind: "update",
                  risk_level: "normal",
                  depends_on_keys: [],
                  before: { 设备名称: "乙方设备C", 月费: "40" },
                  after: { 设备名称: "乙方设备C", 月费: "40", 报告状态: "30天内跟踪" },
                  amount_delta: 40,
                  token_usage_estimate: 120,
                },
              ],
            },
            headers,
          },
        );
        expect([200, 201]).toContain(res.status());
        const json = (await res.json()) as { plan: { plan_uid: string } };
        return json.plan.plan_uid;
      }

      // 3. Create Plan A & submit -> verify notification + MineView "待确认变更" + Reject flow
      const planATitle = `待拒绝月费计划-${suf}`;
      const planAUid = await createThreeItemPlan(planATitle, "t119a");
      const submitARes = await page.request.post(
        `${BASE}/api/v1/projects/${projectUid}/ai/change-plans/${planAUid}/submit-for-approval`,
        { data: {}, headers },
      );
      expect(submitARes.status(), await submitARes.text()).toBe(200);
      const submitAJson = (await submitARes.json()) as {
        approval: { approval_uid: string; status: string };
      };
      const approvalAUid = submitAJson.approval.approval_uid;
      expect(approvalAUid).toMatch(/^apr-/);
      expect(submitAJson.approval.status).toBe("pending");

      // Open /mine and verify bell notification ("AI 待确认") & MineView "待确认变更"
      await page.goto(`${BASE}/mine`);
      const pendingCard = page.getByTestId("mine-pending-approvals");
      await expect(pendingCard).toBeVisible({ timeout: 15000 });
      await expect(pendingCard).toContainText("待确认变更");
      await expect(page.getByTestId(`mine-approval-${approvalAUid}`)).toBeVisible();
      await expect(page.getByTestId(`mine-approval-${approvalAUid}`)).toContainText(planATitle);

      // Open notification bell drawer and verify ai_pending_approval badge
      await page.getByTestId("tool-notifications").click();
      const notifPanel = page.getByTestId("panel-notifications");
      await expect(notifPanel).toBeVisible();
      await expect(notifPanel).toContainText("AI 待确认");
      await page.getByTestId("tool-notifications").click();

      // Run axe-core on MineView (zh-CN)
      await runAxe(page);

      // Reject Plan A from MineView
      const rejectAP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/approvals/${approvalAUid}/reject`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId(`mine-approval-reject-${approvalAUid}`).click();
      expect((await rejectAP).status()).toBe(200);
      await expect(page.getByTestId("mine-approval-notice")).toBeVisible();
      await expect(page.getByTestId(`mine-approval-${approvalAUid}`)).toHaveCount(0);

      // 4. Create Plan B ($70), open in Drawer, submit for approval
      const planBTitle = `设备月费审批计划-${suf}`;
      const planBUid = await createThreeItemPlan(planBTitle, "t119b");

      await page.goto(`${BASE}/projects/${projectUid}?plan=${encodeURIComponent(planBUid)}`);
      const drawer = page.getByTestId("ai-change-plan-drawer");
      await expect(drawer).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("plan-meta-title")).toContainText(planBTitle);
      await expect(page.getByTestId("plan-impact-amount")).toContainText("70");

      const submitBP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planBUid}/submit-for-approval`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-submit-btn").click();
      const submitBResp = await submitBP;
      expect(submitBResp.status()).toBe(200);
      const submitBBody = (await submitBResp.json()) as {
        approval: { approval_uid: string };
      };
      const approvalB1Uid = submitBBody.approval.approval_uid;

      const approvalPanel = page.getByTestId("plan-approval-panel");
      await expect(approvalPanel).toBeVisible({ timeout: 10000 });
      await expect(page.getByTestId("plan-approval-uid")).toContainText(approvalB1Uid);
      await expect(page.getByTestId("plan-approval-status")).toHaveAttribute(
        "data-approval-status",
        "pending",
      );
      await expect(page.getByTestId("plan-approval-nolock-note")).toBeVisible();

      await runAxe(page);

      // Verify deep-link from MineView back to Plan B
      await page.goto(`${BASE}/mine`);
      await expect(page.getByTestId(`mine-approval-${approvalB1Uid}`)).toBeVisible({
        timeout: 15000,
      });
      await page.getByTestId(`mine-approval-open-${approvalB1Uid}`).click();
      await expect(drawer).toBeVisible({ timeout: 15000 });
      await expect(page.getByTestId("plan-approval-uid")).toContainText(approvalB1Uid);

      // 5. Mutate Device 3 behind the scenes ($40 -> $45) while approval is pending (R15/15.2#5b)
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

      // Attempt to approve stale $70 plan -> blocked 409 VERSION_CONFLICT + Conflict Banner
      const approveConflictP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/approvals/${approvalB1Uid}/approve`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-approve-btn").click();
      expect((await approveConflictP).status()).toBe(409);

      const conflictBanner = page.getByTestId("plan-conflict-banner");
      await expect(conflictBanner).toBeVisible({ timeout: 10000 });
      await expect(conflictBanner).toContainText(rec3.record_uid);
      await expect(page.getByTestId("plan-error-banner")).toBeVisible();

      // Re-preview -> total recalculates 70 -> 75, old approval superseded, submit re-enabled
      const repreviewP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planBUid}/repreview`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-repreview-btn").click();
      expect((await repreviewP).status()).toBe(200);

      await expect(conflictBanner).toHaveCount(0);
      await expect(page.getByTestId("plan-impact-amount")).toContainText("75");
      await expect(page.getByTestId("plan-approval-status")).toHaveAttribute(
        "data-approval-status",
        "superseded",
      );
      await expect(page.getByTestId("plan-submit-btn")).toBeEnabled();

      // Re-submit refreshed $75 plan -> creates new approval -> approve succeeds!
      const submitB2P = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/change-plans/${planBUid}/submit-for-approval`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-submit-btn").click();
      const submitB2Resp = await submitB2P;
      expect(submitB2Resp.status()).toBe(200);
      const approvalB2Uid = (
        (await submitB2Resp.json()) as { approval: { approval_uid: string } }
      ).approval.approval_uid;
      expect(approvalB2Uid).not.toBe(approvalB1Uid);
      await expect(page.getByTestId("plan-approval-uid")).toContainText(approvalB2Uid);

      await page.getByTestId("plan-approval-reason-input").fill("已核对最新月费合计 75");
      const approveOkP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/approvals/${approvalB2Uid}/approve`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-approve-btn").click();
      expect((await approveOkP).status()).toBe(200);

      await expect(page.getByTestId("plan-approval-status")).toHaveAttribute(
        "data-approval-status",
        "approved",
      );
      await expect(page.getByTestId("plan-approval-decided-by")).not.toBeEmpty();
      await expect(page.getByTestId("plan-approval-lock-verified")).not.toBeEmpty();
      await expect(page.getByTestId("plan-revoke-btn")).toBeVisible();

      // 6. Switch UI language zh-CN -> en, verify labels translate & business values stay verbatim, axe 0 violations
      await page.getByTestId("tool-avatar").click();
      await page.getByRole("button", { name: "English" }).click();
      await page.getByTestId("tool-avatar").click();

      await expect(approvalPanel).toContainText("Change Approval");
      await expect(page.getByTestId("plan-approval-status")).toHaveText("Approved");
      await expect(page.getByTestId("plan-revoke-btn")).toHaveText("Revoke");
      await expect(page.getByTestId("plan-meta-title")).toContainText(planBTitle);

      await runAxe(page);

      // Revoke unconsumed approved plan
      const revokeP = page.waitForResponse(
        (r) =>
          r.url().endsWith(`/ai/approvals/${approvalB2Uid}/revoke`) &&
          r.request().method() === "POST",
      );
      await page.getByTestId("plan-revoke-btn").click();
      expect((await revokeP).status()).toBe(200);
      await expect(page.getByTestId("plan-approval-status")).toHaveAttribute(
        "data-approval-status",
        "revoked",
      );
      await expect(page.getByTestId("plan-approval-status")).toHaveText("Revoked");
      await expect(page.getByTestId("plan-revoke-btn")).toHaveCount(0);

      // 7. Verify MineView removes all T119 approvals in English, count matches list (R02/2.1#5a) + axe 0 violations
      await page.goto(`${BASE}/mine`);
      await expect(pendingCard).toBeVisible({ timeout: 15000 });
      await expect(pendingCard).toContainText("Pending Approvals");
      await expect(page.getByTestId(`mine-approval-${approvalAUid}`)).toHaveCount(0);
      await expect(page.getByTestId(`mine-approval-${approvalB1Uid}`)).toHaveCount(0);
      await expect(page.getByTestId(`mine-approval-${approvalB2Uid}`)).toHaveCount(0);
      const renderedRowsCount = await pendingCard.locator('li[data-testid^="mine-approval-"]').count();
      await expect(page.getByTestId("mine-pending-approvals-count")).toHaveText(String(renderedRowsCount));
      if (renderedRowsCount === 0) {
        await expect(page.getByTestId("mine-pending-approvals-empty")).toBeVisible();
      }
      await runAxe(page);

      // 8. Narrow-screen responsive + axe check (390x844)
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(pendingCard).toBeVisible();
      await runAxe(page);

      await page.goto(`${BASE}/projects/${projectUid}?plan=${encodeURIComponent(planBUid)}`);
      await expect(drawer).toBeVisible({ timeout: 15000 });
      await expect(approvalPanel).toBeVisible();
      await runAxe(page);

      // 9. Assert business table records were NEVER modified by approval engine (T119 does not commit writes)
      const recordsAfterRes = await page.request.get(
        `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
      );
      expect(recordsAfterRes.status(), await recordsAfterRes.text()).toBe(200);
      const recordsAfter = (
        (await recordsAfterRes.json()) as { records: TableRecordResp[] }
      ).records;
      expect(recordsAfter.length).toBe(3);

      const after1 = recordsAfter.find((r) => r.record_uid === rec1.record_uid)!;
      const after2 = recordsAfter.find((r) => r.record_uid === rec2.record_uid)!;
      const after3 = recordsAfter.find((r) => r.record_uid === rec3.record_uid)!;

      expect(after1.values[nameFieldUid]).toBe("甲方设备A");
      expect(numericValue(after1.values[amountFieldUid])).toBe(10);
      expect(after1.version).toBe(rec1.version);

      expect(after2.values[nameFieldUid]).toBe("甲方设备B");
      expect(numericValue(after2.values[amountFieldUid])).toBe(20);
      expect(after2.version).toBe(rec2.version);

      expect(after3.values[nameFieldUid]).toBe("乙方设备C");
      expect(numericValue(after3.values[amountFieldUid])).toBe(45);
      expect(after3.version).toBe(rec3.version + 1);
    } finally {
      await ctx.close();
    }
  });
});
