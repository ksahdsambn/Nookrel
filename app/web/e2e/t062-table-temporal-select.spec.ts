import { expect, test } from "./support/v030";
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

async function addField(
  page: import("@playwright/test").Page,
  name: string,
  fieldType: string,
  opts?: { optionsCsv?: string },
): Promise<string> {
  const list = page.getByTestId("field-list").locator("li");
  const prevCount = await list.count();
  await page.getByTestId("new-field-name-input").fill(name);
  await page.getByTestId("new-field-type-select").selectOption(fieldType);
  if (opts?.optionsCsv !== undefined) {
    await page.getByTestId("field-cfg-options").fill(opts.optionsCsv);
  }
  await page.getByTestId("add-field-btn").click();
  await expect(list).toHaveCount(prevCount + 1);
  const tid = await list.nth(prevCount).getAttribute("data-testid");
  return tid!.replace("field-row-", "");
}

async function findOptionIdByLabel(
  page: import("@playwright/test").Page,
  fieldUid: string,
  label: string,
): Promise<string> {
  const panel = page.getByTestId(`field-options-panel-${fieldUid}`);
  const row = panel.locator('[data-testid^="option-row-"]', { hasText: label }).first();
  await expect(row).toBeVisible();
  const tid = await row.getAttribute("data-testid");
  return tid!.replace("option-row-", "");
}

test.describe("T062 Structured data table temporal, select & option lifecycle", () => {
  test("preserves pure date across Shanghai and New York timezones, renames and merges options with impact preview, 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctxShanghai = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      timezoneId: "Asia/Shanghai",
    });
    const page = await ctxShanghai.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T062 Team",
          admin_username: "admin62",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin62", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: "T062 日期与选项生命周期项目", description: "T062 E2E" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();

    // Create table
    await page.getByTestId("new-table-name-input").fill("排期与状态表");
    await page.getByTestId("create-table-btn").click();
    await expect(page.getByTestId("active-table-name")).toHaveText("排期与状态表");

    const firstRowTid = await page
      .getByTestId("field-list")
      .locator("li")
      .nth(0)
      .getAttribute("data-testid");
    const fTitle = firstRowTid!.replace("field-row-", "");

    // Add T062 fields: date, datetime, duration, status, multi_select, checkbox
    const fDate = await addField(page, "计划日期", "date");
    const fDateTime = await addField(page, "截止时间", "datetime");
    const fDuration = await addField(page, "预估时长", "duration");
    const fStatus = await addField(page, "审批状态", "status", {
      optionsCsv: "待审, 进行中, 已完成",
    });
    const fMulti = await addField(page, "标签", "multi_select", {
      optionsCsv: "前端, 后端",
    });
    const fCheckbox = await addField(page, "已确认", "checkbox");

    // Inspect stable opt_... IDs for status & multi_select via Option Manager
    await page.getByTestId(`manage-options-btn-${fMulti}`).click();
    const optFeId = await findOptionIdByLabel(page, fMulti, "前端");
    const optBeId = await findOptionIdByLabel(page, fMulti, "后端");
    expect(optFeId.startsWith("opt_")).toBe(true);
    expect(optBeId.startsWith("opt_")).toBe(true);

    await page.getByTestId(`manage-options-btn-${fStatus}`).click();
    const optPendingId = await findOptionIdByLabel(page, fStatus, "待审");
    const optInProgressId = await findOptionIdByLabel(page, fStatus, "进行中");
    const optDoneId = await findOptionIdByLabel(page, fStatus, "已完成");
    expect(optPendingId.startsWith("opt_")).toBe(true);
    expect(optInProgressId.startsWith("opt_")).toBe(true);
    expect(optDoneId.startsWith("opt_")).toBe(true);

    // Switch to classic view to exercise full multi-field record editor form
    await page.getByTestId("records-view-classic-btn").click();

    // Create Record 1
    await page.getByTestId("new-record-btn").click();
    await expect(page.getByTestId("record-editor-form")).toBeVisible();
    await page.getByTestId(`record-input-${fTitle}`).fill("需求评审 A");
    await page.getByTestId(`record-input-${fDate}`).fill("2026-06-15");
    await page.getByTestId(`record-input-${fDateTime}`).fill("2026-06-15T09:30:00+08:00");
    await page.getByTestId(`record-input-${fDuration}`).fill("01:30:00");
    await page.getByTestId(`record-input-${fStatus}`).selectOption(optPendingId);
    await page.getByTestId(`record-multi-${fMulti}-${optFeId}`).check();
    await page.getByTestId(`record-input-${fCheckbox}`).check();
    await page.getByTestId("save-record-btn").click();
    await expect(page.getByTestId("tables-error")).toHaveCount(0);

    // Create Record 2
    await page.getByTestId("new-record-btn").click();
    await expect(page.getByTestId("record-editor-form")).toBeVisible();
    await page.getByTestId(`record-input-${fTitle}`).fill("需求评审 B");
    await page.getByTestId(`record-input-${fDate}`).fill("2026-06-15");
    await page.getByTestId(`record-input-${fDateTime}`).fill("2026-06-15T18:00:00+08:00");
    await page.getByTestId(`record-input-${fDuration}`).fill("01:30:00");
    await page.getByTestId(`record-input-${fStatus}`).selectOption(optPendingId);
    await page.getByTestId(`record-multi-${fMulti}-${optFeId}`).check();
    await page.getByTestId(`record-multi-${fMulti}-${optBeId}`).check();
    await page.getByTestId(`record-input-${fCheckbox}`).check();
    await page.getByTestId("save-record-btn").click();
    await expect(page.getByTestId("tables-error")).toHaveCount(0);

    // Verify both records render pure date 2026-06-15, duration 01:30:00, status 待审 in Asia/Shanghai
    const rows = page.getByTestId("basic-records-table").locator("tbody tr");
    await expect(rows).toHaveCount(2);
    const rec1Uid = (await rows.nth(0).getAttribute("data-testid"))!.replace("record-row-", "");
    const rec2Uid = (await rows.nth(1).getAttribute("data-testid"))!.replace("record-row-", "");

    await expect(page.getByTestId(`cell-${rec1Uid}-${fDate}`)).toHaveText("2026-06-15");
    await expect(page.getByTestId(`cell-${rec2Uid}-${fDate}`)).toHaveText("2026-06-15");
    await expect(page.getByTestId(`cell-${rec1Uid}-${fDuration}`)).toHaveText("01:30:00");
    await expect(page.getByTestId(`cell-${rec1Uid}-${fStatus}`)).toHaveText("待审");
    await expect(page.getByTestId(`cell-${rec2Uid}-${fStatus}`)).toHaveText("待审");
    await expect(page.getByTestId(`cell-${rec2Uid}-${fMulti}`)).toHaveText("前端, 后端");

    // Open a second browser context in America/New_York and assert pure date renders identical 2026-06-15
    const ctxNewYork = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      timezoneId: "America/New_York",
    });
    const pageNY = await ctxNewYork.newPage();
    const lrNY = await pageNY.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin62", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrNY.status()).toBe(200);
    await pageNY.goto(`${BASE}/projects/${puid}/tables`);
    await expect(pageNY.getByTestId("basic-records-table")).toBeVisible();
    await expect(pageNY.getByTestId(`cell-${rec1Uid}-${fDate}`)).toHaveText("2026-06-15");
    await expect(pageNY.getByTestId(`cell-${rec2Uid}-${fDate}`)).toHaveText("2026-06-15");
    await ctxNewYork.close();

    // Rename option "待审" -> "待复核" via Option Manager (stable opt_id preserved)
    await expect(page.getByTestId(`field-options-panel-${fStatus}`)).toBeVisible();
    await page.getByTestId(`rename-option-btn-${optPendingId}`).click();
    await page.getByTestId(`rename-option-input-${optPendingId}`).fill("待复核");
    await page.getByTestId(`save-rename-option-${optPendingId}`).click();

    await expect(page.getByTestId("tables-error")).toHaveCount(0);
    await expect(page.getByTestId(`option-label-${optPendingId}`)).toHaveText("待复核");
    await expect(page.getByTestId(`cell-${rec1Uid}-${fStatus}`)).toHaveText("待复核");
    await expect(page.getByTestId(`cell-${rec2Uid}-${fStatus}`)).toHaveText("待复核");

    // Delete / Merge "待复核": verify impact preview shows 2, merge into "进行中", confirm
    await page.getByTestId(`delete-option-btn-${optPendingId}`).click();
    await expect(page.getByTestId("option-impact-panel")).toBeVisible();
    await expect(page.getByTestId("option-impact-count")).toHaveText("2");

    // Run axe-core with Option Manager & Impact Preview panel open
    await runAxe(page);

    await page.getByTestId("option-merge-target-select").selectOption(optInProgressId);
    await page.getByTestId("confirm-delete-option-btn").click();

    await expect(page.getByTestId("tables-error")).toHaveCount(0);
    await expect(page.getByTestId("option-impact-panel")).toHaveCount(0);
    await expect(page.getByTestId(`option-row-${optPendingId}`)).toHaveCount(0);
    await expect(page.getByTestId(`cell-${rec1Uid}-${fStatus}`)).toHaveText("进行中");
    await expect(page.getByTestId(`cell-${rec2Uid}-${fStatus}`)).toHaveText("进行中");

    // Final axe-core pass on settled view
    await runAxe(page);

    await ctxShanghai.close();
  });
});
