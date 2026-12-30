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

  test("renames existing data table via tab button, double-click, more menu, and fields drawer with viewer protection & 0 axe violations", async ({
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
          team_name: "Nookrel T059 Rename Team",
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

    const suf = Date.now().toString(36);
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: `表重命名项目 ${suf}`, description: "Table Rename E2E" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {
        name: "内容排期",
        fields: [{ name: "名称", field_type: "text", is_primary: true }],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tuid = (await tblResp.json()).table.table_uid as string;

    // Create a viewer member for read-only verification
    const viewerUsername = `viewer59_${suf}`;
    const uResp = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {
        username: viewerUsername,
        password: "ViewerPassword123!",
        display_name: "Viewer 59",
      },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = (await uResp.json()).user_uid as string;
    const memResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    await page.goto(`${BASE}/projects/${puid}/tables/${tuid}`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await expect(page.getByTestId("active-table-name")).toHaveText("内容排期");
    await expect(page.getByTestId(`table-tab-${tuid}`)).toContainText("内容排期");

    // 1. Rename via active tab pencil button + Save button
    await page.getByTestId("active-table-rename-btn").click();
    await expect(page.getByTestId("table-rename-form")).toBeVisible();
    await runAxe(page);
    await page.getByTestId("table-rename-input").fill("Q3 内容排期");
    await page.getByTestId("table-rename-save-btn").click();
    await expect(page.getByTestId("table-rename-form")).toHaveCount(0);
    await expect(page.getByTestId("active-table-name")).toHaveText("Q3 内容排期");
    await expect(page.getByTestId(`table-tab-${tuid}`)).toContainText("Q3 内容排期");

    // Subsequent inline record creation MUST succeed with updated schema_version (zero 409 conflict!)
    const quickInput = page.getByTestId("grid-quick-add-input");
    await quickInput.fill("改名后首条记录");
    await quickInput.press("Enter");
    await expect(page.getByTestId("virtual-table-grid")).toContainText("改名后首条记录");
    await expect(page.getByTestId("tables-error")).toHaveCount(0);

    // 2. Double-click tab -> Escape cancels cleanly without mutating name
    await page.getByTestId(`table-tab-${tuid}`).dblclick();
    await expect(page.getByTestId("table-rename-form")).toBeVisible();
    await page.getByTestId("table-rename-input").fill("将被取消的临时名称");
    await page.getByTestId("table-rename-input").press("Escape");
    await expect(page.getByTestId("table-rename-form")).toHaveCount(0);
    await expect(page.getByTestId("active-table-name")).toHaveText("Q3 内容排期");

    // 3. Rename via top-right "⋯" menu -> Enter submits
    await page.getByTestId("tables-more-menu-btn").click();
    await page.getByTestId("more-rename-table-btn").click();
    await expect(page.getByTestId("table-rename-form")).toBeVisible();
    await page.getByTestId("table-rename-input").fill("市场排期总表");
    await page.getByTestId("table-rename-input").press("Enter");
    await expect(page.getByTestId("active-table-name")).toHaveText("市场排期总表");
    await expect(page.getByTestId(`table-tab-${tuid}`)).toContainText("市场排期总表");

    // 4. Rename & edit description via Fields SlideDrawer -> persists across reload
    await page.getByTestId("open-fields-drawer-btn").click();
    await expect(page.getByTestId("drawer-table-name-input")).toHaveValue("市场排期总表");
    await page.getByTestId("drawer-table-name-input").fill("年度营销排期");
    await page.getByTestId("drawer-table-desc-input").fill("记录各渠道投放计划");
    await page.getByTestId("drawer-table-meta-save-btn").click();
    await expect(page.getByTestId("active-table-name")).toHaveText("年度营销排期");
    await page.keyboard.press("Escape");

    await page.reload();
    await expect(page.getByTestId("active-table-name")).toHaveText("年度营销排期");
    await expect(page.getByTestId(`table-tab-${tuid}`)).toContainText("年度营销排期");
    await expect(page.getByTestId("virtual-table-grid")).toContainText("改名后首条记录");
    await runAxe(page);
    await ctx.close();

    // 5. Viewer read-only protection: no rename button, double-click does not open form
    const viewerCtx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const viewerPage = await viewerCtx.newPage();
    const vlr = await viewerPage.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: viewerUsername, password: "ViewerPassword123!" },
      headers: { origin },
    });
    expect(vlr.status()).toBe(200);

    await viewerPage.goto(`${BASE}/projects/${puid}/tables/${tuid}`);
    await expect(viewerPage.getByTestId("active-table-name")).toHaveText("年度营销排期");
    await expect(viewerPage.getByTestId("active-table-rename-btn")).toHaveCount(0);
    await viewerPage.getByTestId(`table-tab-${tuid}`).dblclick();
    await expect(viewerPage.getByTestId("table-rename-form")).toHaveCount(0);
    await runAxe(viewerPage);
    await viewerCtx.close();
  });

  test("required-primary table row creation, inline column header rename, row name editing & multi_select fixes", async ({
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
          team_name: "Nookrel T059 Required Team",
          admin_username: "admin59req",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin59req", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { locale: "zh-CN" },
    });

    const suf = Date.now().toString(36);
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: `ArgusFA-${suf}`, description: "Required primary field & inline rename E2E" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {
        name: "Argus文本资产",
        fields: [
          { name: "名称", field_type: "text", is_primary: true, is_required: true },
          {
            name: "状态",
            field_type: "status",
            config: {
              options: [
                { id: "opt_todo", label: "待开始", color: "#64748b", order: 0 },
                { id: "opt_doing", label: "进行中", color: "#2563eb", order: 1 },
                { id: "opt_done", label: "已完成", color: "#16a34a", order: 2 },
              ],
            },
          },
          {
            name: "标签",
            field_type: "multi_select",
            config: {
              options: [
                { id: "tag_core", label: "核心", color: "#2563eb", order: 0 },
                { id: "tag_ext", label: "外包", color: "#16a34a", order: 1 },
              ],
            },
          },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const fields = tblJson.table.fields as Array<{ field_uid: string; name: string }>;
    const fName = fields[0]!.field_uid;
    const fStatus = fields[1]!.field_uid;
    const fTags = fields[2]!.field_uid;

    await page.goto(`${BASE}/projects/${puid}/tables/${tuid}`);
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();

    // 1. Clicking "+ 新增记录" on required-primary table opens staged inline row with ZERO error banner
    await page.getByTestId("new-record-btn").click();
    await expect(page.getByTestId("tables-error")).toHaveCount(0);
    await expect(page.getByTestId("grid-pending-new-row")).toBeVisible();
    const pendingEditor = page.getByTestId(`grid-pending-editor-${fName}`);
    await expect(pendingEditor).toBeVisible();
    await pendingEditor.fill("首批资产A");
    await pendingEditor.press("Enter");
    await expect(page.getByTestId("grid-pending-new-row")).toHaveCount(0);
    const dataRows = page.locator('[role="row"][data-testid^="grid-row-"]');
    await expect(dataRows).toHaveCount(1);
    await expect(dataRows.first()).toContainText("首批资产A");

    // 2. Typing into quick-add row then clicking "+ 新增记录" commits the typed row instead of discarding
    await page.getByTestId("grid-quick-add-input").fill("第二批资产B");
    await page.getByTestId("new-record-btn").click();
    await expect(page.getByTestId("tables-error")).toHaveCount(0);
    await expect(dataRows).toHaveCount(2);
    await expect(dataRows.nth(1)).toContainText("第二批资产B");

    // 3. Pressing Enter in empty quick-add shows friendly named notice (not raw fld_...)
    await page.getByTestId("grid-quick-add-input").click();
    await page.getByTestId("grid-quick-add-input").press("Enter");
    await expect(page.getByTestId("tables-error")).toHaveCount(0);
    await expect(page.getByTestId("grid-notice")).toContainText("名称");
    await expect(page.getByTestId("grid-notice")).not.toContainText("fld_");

    // 4. Direct column header rename via double-click on frozen primary column "名称" -> "资产名称"
    await page.getByTestId(`grid-col-header-${fName}`).dblclick();
    const renameNameInput = page.getByTestId(`grid-col-header-rename-input-${fName}`);
    await expect(renameNameInput).toBeVisible();
    await renameNameInput.fill("资产名称");
    await renameNameInput.press("Enter");
    await expect(page.getByTestId(`grid-col-header-${fName}`)).toHaveText("资产名称");

    // 5. Direct column header rename via header edit icon button on "状态" -> "流转状态"
    await page.getByTestId(`grid-col-header-${fStatus}`).hover();
    await page.getByTestId(`grid-col-header-rename-btn-${fStatus}`).click();
    const renameStatusInput = page.getByTestId(`grid-col-header-rename-input-${fStatus}`);
    await expect(renameStatusInput).toBeVisible();
    await renameStatusInput.fill("流转状态");
    await renameStatusInput.press("Enter");
    await expect(page.getByTestId(`grid-col-header-${fStatus}`)).toHaveText("流转状态");

    // Reload and verify renamed columns persist
    await page.reload();
    await expect(page.getByTestId(`grid-col-header-${fName}`)).toHaveText("资产名称");
    await expect(page.getByTestId(`grid-col-header-${fStatus}`)).toHaveText("流转状态");

    // 6. Modify row name via row-header double-click
    const firstRowTestId = await dataRows.first().getAttribute("data-testid");
    const rec1Uid = firstRowTestId!.replace("grid-row-", "");
    await page.getByTestId(`grid-row-header-${rec1Uid}`).dblclick();
    const rowNameEditor = page.getByTestId(`grid-editor-${rec1Uid}-${fName}`);
    await expect(rowNameEditor).toBeVisible();
    await rowNameEditor.fill("首批资产A-已改名");
    await rowNameEditor.press("Enter");
    await expect(page.getByTestId(`grid-cell-${rec1Uid}-${fName}`)).toHaveText("首批资产A-已改名");

    // 7. Inline edit multi_select column with comma-separated labels -> resolves to option IDs & persists
    await page.getByTestId(`grid-cell-${rec1Uid}-${fTags}`).dblclick();
    const tagsEditor = page.getByTestId(`grid-editor-${rec1Uid}-${fTags}`);
    await expect(tagsEditor).toBeVisible();
    await tagsEditor.fill("核心, 外包");
    await tagsEditor.press("Enter");
    await expect(page.getByTestId(`grid-cell-${rec1Uid}-${fTags}`)).toHaveText("核心, 外包");

    await page.reload();
    await expect(page.getByTestId(`grid-cell-${rec1Uid}-${fName}`)).toHaveText("首批资产A-已改名");
    await expect(page.getByTestId(`grid-cell-${rec1Uid}-${fTags}`)).toHaveText("核心, 外包");

    await runAxe(page);
    await ctx.close();
  });

  test("deletes columns and rows via header buttons, selection bar, context menus, Delete key, quick-add clear & detail drawer with 0 axe violations", async ({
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
          team_name: "Nookrel T059 Delete Team",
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

    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { locale: "zh-CN" },
    });

    const suf = Date.now().toString(36);
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: `列行删除测试-${suf}`, description: "Column & Row Delete E2E" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {
        name: "凭证清单",
        fields: [
          { name: "名称", field_type: "text", is_primary: true, is_required: true },
          {
            name: "账户/公钥",
            field_type: "status",
            config: {
              options: [
                { id: "opt_todo", label: "待开始", color: "#64748b", order: 0 },
                { id: "opt_doing", label: "进行中", color: "#2563eb", order: 1 },
                { id: "opt_done", label: "已完成", color: "#16a34a", order: 2 },
              ],
            },
          },
          { name: "密码/密钥", field_type: "text" },
          { name: "备注", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const fields = tblJson.table.fields as Array<{ field_uid: string; name: string }>;
    const fName = fields[0]!.field_uid;
    const fStatus = fields[1]!.field_uid;
    const fSecret = fields[2]!.field_uid;
    const fNote = fields[3]!.field_uid;

    await page.goto(`${BASE}/projects/${puid}/tables/${tuid}`);
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();

    // 1. Dirty quick-add clear: select "进行中" -> clear button appears -> click resets draft
    const qaStatusSelect = page.getByTestId(`grid-quick-add-field-${fStatus}`);
    await expect(qaStatusSelect).toBeVisible();
    await qaStatusSelect.selectOption("opt_doing");
    await expect(qaStatusSelect).toHaveValue("opt_doing");
    const qaClearBtn = page.getByTestId("grid-quick-add-clear-btn");
    await expect(qaClearBtn).toBeVisible();
    await qaClearBtn.click();
    await expect(qaStatusSelect).toHaveValue("");
    await expect(qaClearBtn).toHaveCount(0);

    // 2. Column header delete button -> standalone confirmation modal WITHOUT opening Fields Drawer
    await page.getByTestId(`grid-col-header-${fNote}`).hover();
    await page.getByTestId(`grid-col-header-delete-btn-${fNote}`).click();
    const deleteModal = page.locator('[data-testid="field-delete-preview-panel"]');
    await expect(deleteModal).toBeVisible();
    await page.locator('[data-testid="field-delete-confirm-btn"]').click();
    await expect(deleteModal).toHaveCount(0);
    await expect(page.getByTestId(`grid-col-header-${fNote}`)).toHaveCount(0);

    // 3. Selecting column header on empty table -> selection bar delete column button
    await page.getByTestId(`grid-col-header-${fSecret}`).click();
    await expect(page.getByTestId("grid-selection-bar")).toBeVisible();
    await expect(page.getByTestId("grid-delete-selected-col-btn")).toBeVisible();
    await page.getByTestId("grid-delete-selected-col-btn").click();
    await expect(deleteModal).toBeVisible();
    await page.locator('[data-testid="field-delete-confirm-btn"]').click();
    await expect(deleteModal).toHaveCount(0);
    await expect(page.getByTestId(`grid-col-header-${fSecret}`)).toHaveCount(0);

    // 4. Column right-click context menu & primary column delete protection
    await page.getByTestId(`grid-col-header-${fName}`).click({ button: "right" });
    await expect(page.getByTestId("grid-col-context-menu")).toBeVisible();
    await expect(page.getByTestId("grid-col-ctx-delete")).toBeDisabled();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("grid-col-context-menu")).toHaveCount(0);

    await page.getByTestId(`grid-col-header-${fStatus}`).click({ button: "right" });
    await expect(page.getByTestId("grid-col-context-menu")).toBeVisible();
    await expect(page.getByTestId("grid-col-ctx-delete")).toBeEnabled();
    await page.getByTestId("grid-col-ctx-delete").click();
    await expect(deleteModal).toBeVisible();
    await page.locator('[data-testid="field-delete-confirm-btn"]').click();
    await expect(deleteModal).toHaveCount(0);
    await expect(page.getByTestId(`grid-col-header-${fStatus}`)).toHaveCount(0);

    // 5. Row creation & all 4 row deletion flows
    const dataRows = page.locator('[role="row"][data-testid^="grid-row-"]');
    const quickInput = page.getByTestId("grid-quick-add-input");
    for (let i = 1; i <= 4; i++) {
      await quickInput.fill(`行${i}`);
      await quickInput.press("Enter");
      await expect(dataRows).toHaveCount(i);
    }

    const rowUids: string[] = [];
    for (let i = 0; i < 4; i++) {
      const tid = await dataRows.nth(i).getAttribute("data-testid");
      rowUids.push(tid!.replace("grid-row-", ""));
    }
    const [r1, r2, r3, r4] = rowUids as [string, string, string, string];

    // 5a. Delete 行1 via row header 1-click trash button -> 3 rows
    await page.getByTestId(`grid-row-header-${r1}`).hover();
    await page.getByTestId(`grid-row-delete-${r1}`).click();
    await expect(dataRows).toHaveCount(3);

    // 5b. Delete 行2 via right-click row context menu -> 2 rows
    await page.getByTestId(`grid-row-header-${r2}`).click({ button: "right" });
    await expect(page.getByTestId("grid-row-context-menu")).toBeVisible();
    await page.getByTestId("grid-row-ctx-delete").click();
    await expect(dataRows).toHaveCount(2);

    // 5c. Delete 行3 via selecting row header + keyboard Delete -> 1 row
    await page.getByTestId(`grid-row-header-${r3}`).click();
    await expect(page.getByTestId("grid-selection-bar")).toBeVisible();
    await page.keyboard.press("Delete");
    await expect(dataRows).toHaveCount(1);

    // 5d. Delete 行4 via record detail drawer -> drawer closes & 0 rows
    await page.getByTestId(`grid-row-header-${r4}`).hover();
    await page.getByTestId(`grid-row-detail-${r4}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    await page.getByTestId("record-detail-delete-btn").click();
    await expect(page.getByTestId("record-detail-delete-confirm-btn")).toBeVisible();
    await page.getByTestId("record-detail-delete-confirm-btn").click();
    await expect(page.getByTestId("record-detail-drawer")).toHaveCount(0);
    await expect(dataRows).toHaveCount(0);

    // Reload and confirm persistence + 0 axe violations
    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId(`grid-col-header-${fName}`)).toHaveText("名称");
    await expect(page.getByTestId(`grid-col-header-${fStatus}`)).toHaveCount(0);
    await expect(page.getByTestId(`grid-col-header-${fSecret}`)).toHaveCount(0);
    await expect(page.getByTestId(`grid-col-header-${fNote}`)).toHaveCount(0);
    await expect(dataRows).toHaveCount(0);

    await runAxe(page);
    await ctx.close();
  });

  test("soft-deletes data tables via tab context menu & more menu, blocks viewers, auto-switches/empties cleanly, restores from Recycle Bin & passes axe-core", async ({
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
          team_name: "Nookrel T059 SoftDelete Team",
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

    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { locale: "zh-CN" },
    });

    const suf = Date.now().toString(36);
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: `数据表删除回收站-${suf}`, description: "Table Soft Delete E2E" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    // Seed 2 tables with 1 record each
    const t1Resp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {
        name: "表 Alpha",
        fields: [{ name: "名称", field_type: "text", is_primary: true }],
      },
    });
    expect(t1Resp.status()).toBe(201);
    const t1Json = await t1Resp.json();
    const t1 = t1Json.table.table_uid as string;
    const f1 = t1Json.table.fields[0].field_uid as string;

    const r1Resp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${t1}/records`,
      {
        headers: { "x-csrf-token": csrf, origin },
        data: { values: { [f1]: "Alpha 记录 1" } },
      },
    );
    expect(r1Resp.status()).toBe(201);

    const t2Resp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {
        name: "表 Beta",
        fields: [{ name: "名称", field_type: "text", is_primary: true }],
      },
    });
    expect(t2Resp.status()).toBe(201);
    const t2Json = await t2Resp.json();
    const t2 = t2Json.table.table_uid as string;
    const f2 = t2Json.table.fields[0].field_uid as string;

    const r2Resp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${t2}/records`,
      {
        headers: { "x-csrf-token": csrf, origin },
        data: { values: { [f2]: "Beta 记录 1" } },
      },
    );
    expect(r2Resp.status()).toBe(201);

    // Seed viewer member
    const viewerUsername = `viewer59del_${suf}`;
    const uResp = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { "x-csrf-token": csrf, origin },
      data: {
        username: viewerUsername,
        password: "ViewerPassword123!",
        display_name: "Viewer 59 Delete",
      },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = (await uResp.json()).user_uid as string;
    const memResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    // Open tables workspace and ensure 表 Alpha is active
    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await expect(page.getByTestId(`table-tab-${t1}`)).toBeVisible();
    await expect(page.getByTestId(`table-tab-${t2}`)).toBeVisible();
    await page.getByTestId(`table-tab-${t1}`).click();
    await expect(page.getByTestId("active-table-name")).toHaveText("表 Alpha");

    // 1. Right-click table-tab-${t1} -> context menu -> delete modal -> axe check -> Cancel
    await page.getByTestId(`table-tab-${t1}`).click({ button: "right" });
    await expect(page.getByTestId("resource-tab-context-menu")).toBeVisible();
    await page.getByTestId("tab-ctx-delete-btn").click();
    await expect(page.getByTestId("resource-delete-confirm-modal")).toBeVisible();
    await expect(page.getByTestId("resource-delete-target-name")).toContainText("表 Alpha");
    await expect(page.getByTestId("resource-delete-recycle-hint")).toBeVisible();
    await runAxe(page);
    await page.getByTestId("resource-delete-cancel-btn").click();
    await expect(page.locator('[data-testid="resource-delete-confirm-modal"]')).toHaveCount(0);
    await expect(page.getByTestId(`table-tab-${t1}`)).toBeVisible();

    // 2. Delete 表 Alpha via more-delete-table-btn -> toast + tab removed + auto-switched to 表 Beta
    await page.getByTestId("tables-more-menu-btn").click();
    await page.getByTestId("more-delete-table-btn").click();
    await expect(page.getByTestId("resource-delete-confirm-modal")).toBeVisible();
    await expect(page.getByTestId("resource-delete-target-name")).toContainText("表 Alpha");
    await page.getByTestId("resource-delete-confirm-btn").click();
    await expect(page.locator('[data-testid="resource-delete-confirm-modal"]')).toHaveCount(0);
    await expect(page.getByTestId("tables-info")).toBeVisible();
    await expect(page.getByTestId("tables-info")).toContainText("表 Alpha");
    await expect(page.locator(`[data-testid="table-tab-${t1}"]`)).toHaveCount(0);
    await expect(page.getByTestId("active-table-name")).toHaveText("表 Beta");
    await expect(page.getByTestId("virtual-table-grid")).toContainText("Beta 记录 1");

    // 3. Viewer protection in a second browser context
    const viewerCtx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const viewerPage = await viewerCtx.newPage();
    const vlr = await viewerPage.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: viewerUsername, password: "ViewerPassword123!" },
      headers: { origin },
    });
    expect(vlr.status()).toBe(200);

    await viewerPage.goto(`${BASE}/projects/${puid}/tables`);
    await expect(viewerPage.getByTestId("tables-workspace")).toBeVisible();
    await expect(viewerPage.getByTestId(`table-tab-${t2}`)).toBeVisible();
    await viewerPage.getByTestId(`table-tab-${t2}`).click({ button: "right" });
    await expect(
      viewerPage.locator('[data-testid="resource-tab-context-menu"]'),
    ).toHaveCount(0);
    await viewerPage.getByTestId("tables-more-menu-btn").click();
    await expect(viewerPage.locator('[data-testid="table-export-toolbar"]')).toBeVisible();
    await expect(viewerPage.locator('[data-testid="more-delete-table-btn"]')).toHaveCount(0);
    await viewerCtx.close();

    // 4. Back as admin: delete 表 Beta via right-click context menu -> clean empty state
    await page.getByTestId(`table-tab-${t2}`).click({ button: "right" });
    await expect(page.getByTestId("resource-tab-context-menu")).toBeVisible();
    await page.getByTestId("tab-ctx-delete-btn").click();
    await expect(page.getByTestId("resource-delete-confirm-modal")).toBeVisible();
    await expect(page.getByTestId("resource-delete-target-name")).toContainText("表 Beta");
    await page.getByTestId("resource-delete-confirm-btn").click();
    await expect(page.locator('[data-testid="resource-delete-confirm-modal"]')).toHaveCount(0);
    await expect(page.locator(`[data-testid="table-tab-${t2}"]`)).toHaveCount(0);
    await expect(page.getByTestId("tables-info")).toBeVisible();
    await expect(page.getByTestId("tables-info")).toContainText("表 Beta");
    const emptyState = page.getByTestId("table-records-panel").locator(".nk-empty-state");
    await expect(emptyState).toBeVisible();
    await expect(emptyState).toContainText(/当前项目暂无数据表|No data tables in this project yet/);
    await expect(emptyState.getByRole("button", { name: /新建数据表|Create Table/ })).toBeVisible();

    // 5. Verify Recycle Bin API & restore 表 Alpha -> table tab and record reappear intact
    const rbResp = await page.request.get(`${BASE}/api/v1/recycle-bin?resource_type=table`);
    expect(rbResp.status()).toBe(200);
    const rbJson = (await rbResp.json()) as {
      items: Array<{ resource_type: string; resource_uid: string }>;
    };
    expect(rbJson.items.some((item) => item.resource_type === "table" && item.resource_uid === t1)).toBe(
      true,
    );

    const restoreResp = await page.request.post(
      `${BASE}/api/v1/recycle-bin/table/${t1}/restore`,
      {
        headers: { "x-csrf-token": csrf, origin },
        data: {},
      },
    );
    expect(restoreResp.status()).toBe(200);

    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await expect(page.getByTestId(`table-tab-${t1}`)).toBeVisible();
    await expect(page.getByTestId("active-table-name")).toHaveText("表 Alpha");
    await expect(page.getByTestId("virtual-table-grid")).toContainText("Alpha 记录 1");

    await runAxe(page);
    await ctx.close();
  });
});
