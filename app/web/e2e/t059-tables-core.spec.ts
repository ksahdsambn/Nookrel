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
      page.getByTestId("records-empty").or(page.getByTestId("grid-empty-hint")),
    ).toBeVisible();

    await ctx.close();
  });
});
