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

test.describe("T059 Structured data tables core & basic record list", () => {
  test("creates table, adds/edits records, renames & reorders fields preserving values, duplicates structure with 0 records, 0 axe violations", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const origin = new URL(BASE).origin;

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T059 Team",
          admin_username: "admin59",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin59", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: "数据表测试项目", description: "T059 E2E" },
    });
    expect(projResp.status()).toBe(201);
    const projJson = await projResp.json();
    const puid = projJson.project.project_uid as string;

    // Open tables tab
    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();

    // Create a structured table via Popover
    await page.getByTestId("open-create-menu-btn").click();
    await page.getByTestId("new-table-name-input").fill("采购明细表");
    await page.getByTestId("create-table-btn").click();
    await expect(page.getByTestId("active-table-name")).toHaveText("采购明细表");

    // Add a second field "备注" via Fields SlideDrawer
    await page.getByTestId("open-fields-drawer-btn").click();
    await page.getByTestId("new-field-name-input").fill("备注");
    await page.getByTestId("add-field-btn").click();
    await expect(page.getByTestId("field-list").locator("li")).toHaveCount(2);

    const fieldRows = page.getByTestId("field-list").locator("li");
    const firstTestId = await fieldRows.nth(0).getAttribute("data-testid");
    const secondTestId = await fieldRows.nth(1).getAttribute("data-testid");
    const f1 = firstTestId!.replace("field-row-", "");
    const f2 = secondTestId!.replace("field-row-", "");
    await page.keyboard.press("Escape");

    // Switch to classic record list view to exercise classic row form & table headers
    await page.getByTestId("tables-more-menu-btn").click();
    await page.getByTestId("records-view-classic-btn").click();

    // Create a record
    await page.getByTestId("new-record-btn").click();
    await page.getByTestId(`record-input-${f1}`).fill("服务器采购");
    await page.getByTestId(`record-input-${f2}`).fill("第一季度");
    await page.getByTestId("save-record-btn").click();
    await expect(page.getByTestId("basic-records-table")).toContainText("服务器采购");
    await expect(page.getByTestId("basic-records-table")).toContainText("第一季度");

    // Rename first field & reorder second field left -> old record values remain intact!
    await page.getByTestId("open-fields-drawer-btn").click();
    await page.getByTestId(`rename-field-btn-${f1}`).click();
    await page.getByTestId(`rename-field-input-${f1}`).fill("事项名称");
    await page.getByTestId(`save-rename-field-${f1}`).click();
    await expect(page.getByTestId(`col-header-${f1}`)).toContainText("事项名称");
    await expect(page.getByTestId("basic-records-table")).toContainText("服务器采购");

    await page.getByTestId(`move-left-field-${f2}`).click();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("basic-records-table").locator("thead th").nth(0)).toHaveText("备注");
    await expect(page.getByTestId("basic-records-table")).toContainText("服务器采购");

    // Edit record
    const recRowTestId = await page
      .getByTestId("basic-records-table")
      .locator("tbody tr")
      .first()
      .getAttribute("data-testid");
    const ruid = recRowTestId!.replace("record-row-", "");
    await page.getByTestId(`edit-record-btn-${ruid}`).click();
    await page.getByTestId(`record-input-${f2}`).fill("已更新备注");
    await page.getByTestId("save-record-btn").click();
    await expect(page.getByTestId(`cell-${ruid}-${f2}`)).toHaveText("已更新备注");

    await runAxe(page);

    // Duplicate structure -> copy has 0 records
    await page.getByTestId("tables-more-menu-btn").click();
    await page.getByTestId("duplicate-structure-btn").click();
    await expect(page.getByTestId("tables-info")).toBeVisible();
    await expect(
      page.getByTestId("records-empty").or(page.getByTestId("grid-quick-add-row")),
    ).toBeVisible();

    await ctx.close();
  });

  test("Excel-style inline quick-add, 1-click controls, and clean empty grid", async ({ browser }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const origin = new URL(BASE).origin;

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T059 Inline Team",
          admin_username: "admin59inline",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin59inline", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    const suf = Date.now().toString(36);
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: `Inline Grid ${suf}`, description: "T059 Inline UX" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();

    // Create table via Popover
    await page.getByTestId("open-create-menu-btn").click();
    await page.getByTestId("new-table-name-input").fill("快捷录入表");
    await page.getByTestId("create-table-btn").click();
    await expect(page.getByTestId("active-table-name")).toHaveText("快捷录入表");

    // Empty table: summary footer and statusbar stay hidden, while quick-add input sits directly under headers
    await expect(page.getByTestId("grid-summary-footer")).toHaveCount(0);
    await expect(page.getByTestId("grid-statusbar")).toHaveCount(0);
    const quickInput = page.getByTestId("grid-quick-add-input");
    await expect(quickInput).toBeVisible();

    // Verify user can explicitly toggle Summary Row ON even on an empty table, then back OFF
    await page.getByTestId("grid-summary-toggle-btn").click();
    await expect(page.getByTestId("grid-summary-footer")).toBeVisible();
    await page.getByTestId("grid-summary-toggle-btn").click();
    await expect(page.getByTestId("grid-summary-footer")).toHaveCount(0);

    // Add a status column and a checkbox column via header "+" quick-add popover
    await page.getByTestId("grid-add-col-header-btn").click();
    await page.getByTestId("grid-quick-col-name").fill("进度");
    await page.getByTestId("grid-quick-col-type").selectOption("status");
    await page.getByTestId("grid-quick-col-submit").click();

    await page.getByTestId("grid-add-col-header-btn").click();
    await page.getByTestId("grid-quick-col-name").fill("已确认");
    await page.getByTestId("grid-quick-col-type").selectOption("checkbox");
    await page.getByTestId("grid-quick-col-submit").click();

    // 1. Type directly into always-ready inline quick-add row + Enter -> creates first row immediately
    await quickInput.fill("第一条内联记录");
    await quickInput.press("Enter");
    const dataRows = page.locator('[role="row"][data-testid^="grid-row-"]');
    const firstRow = dataRows.first();
    await expect(firstRow).toContainText("第一条内联记录");
    // Re-enable summary footer and confirm it shows on populated table
    await page.getByTestId("grid-summary-toggle-btn").click();
    await expect(page.getByTestId("grid-summary-footer")).toBeVisible();

    // 2. Clicking "+ 新增记录" in Grid view immediately inserts a row and focuses inline editor
    // Also verify double-clicking the active editor does NOT wipe typed input
    await page.getByTestId("new-record-btn").click();
    const cellEditor = page.locator('[data-grid-cell-editor="true"]');
    await expect(cellEditor).toBeVisible();
    await cellEditor.fill("按钮一键内联新增");
    await cellEditor.dblclick();
    await expect(cellEditor).toHaveValue("按钮一键内联新增");
    await cellEditor.press("Enter");
    await expect(dataRows).toHaveCount(2);
    await expect(page.getByTestId("virtual-table-grid")).toContainText("按钮一键内联新增");
    // Pressing Enter on the last row focuses the quick-add input for rapid entry
    await expect(quickInput).toBeFocused();

    // 3. Single-click status cell opens native <select> inline dropdown with default options
    const statusCell = firstRow.locator('[role="gridcell"]').nth(1);
    await statusCell.click();
    const selectEditor = page.locator('select[data-grid-cell-editor="true"]');
    await expect(selectEditor).toBeVisible();
    const optValues = await selectEditor.locator("option").evaluateAll((els) =>
      els.map((e) => (e as HTMLOptionElement).value).filter((v) => v !== ""),
    );
    expect(optValues.length).toBeGreaterThanOrEqual(3);
    await selectEditor.selectOption(optValues[1]!);
    await expect(firstRow).toContainText("进行中");

    // 4. Single-click checkbox toggles directly
    const firstCheck = firstRow.locator('input[type="checkbox"].nk-grid-checkbox').first();
    await expect(firstCheck).not.toBeChecked();
    await firstCheck.click();
    await expect(firstCheck).toBeChecked();

    await runAxe(page);
    await ctx.close();
  });
});
