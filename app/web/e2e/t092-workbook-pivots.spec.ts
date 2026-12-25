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

test.describe("T092 Workbook PivotTable Grouping, Aggregation, Refresh & Layout Change", () => {
  test("verifies pivot grouping, refresh after source edit, reload layout change, and bilingual axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T092 Team",
          admin_username: "admin92",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin92", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB92 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Pivot ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    const entries: Array<[string, string]> = [
      ["A1", "Category"], ["B1", "Month"], ["C1", "Cost"],
      ["A2", "Compute"], ["B2", "2026-01"], ["C2", "120"],
      ["A3", "Compute"], ["B3", "2026-02"], ["C3", "180"],
      ["A4", "Storage"], ["B4", "2026-01"], ["C4", "60"],
    ];
    for (const [addr, val] of entries) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }

    // Create pivot by Category / SUM(Cost) -> Compute 300, Storage 60, Total 360
    await page.getByTestId("wb-pivot-name-input").fill("CostPivot");
    await page.getByTestId("wb-pivot-range-input").fill("A1:C4");
    await page.getByTestId("wb-pivot-row-input").fill("Category");
    await page.getByTestId("wb-pivot-val-input").fill("Cost");
    await page.getByTestId("wb-pivot-agg-select").selectOption("sum");
    await page.getByTestId("wb-pivot-save-btn").click();
    await expect(page.getByTestId("wb-pivot-table")).toContainText("300");
    await expect(page.getByTestId("wb-pivot-table")).toContainText("360");

    // Edit C2 -> 220 -> Compute becomes 400, Total becomes 460
    await page.getByTestId("wb-cell-C2").click();
    await page.getByTestId("wb-formula-input").fill("220");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-pivot-table")).toContainText("400");
    await expect(page.getByTestId("wb-pivot-table")).toContainText("460");
    await runAxe(page);

    // Reload and change layout to group by Month (2026-01 = 280, 2026-02 = 180)
    await page.reload({ waitUntil: "networkidle" });
    await expect(
      page.getByTestId("workbook-editor").or(page.getByTestId("filter-type-workbooks")).first(),
    ).toBeVisible();
    if (await page.getByTestId("filter-type-workbooks").isVisible()) {
      await page.getByTestId("filter-type-workbooks").click();
      await page.locator('[data-testid^="workbook-tab-"]').first().click();
    }
    await page.getByTestId("wb-pivot-edit-btn").click();
    await page.getByTestId("wb-pivot-row-input").fill("Month");
    await page.getByTestId("wb-pivot-save-btn").click();
    await expect(page.getByTestId("wb-pivot-table")).toContainText("2026-01");
    await expect(page.getByTestId("wb-pivot-table")).toContainText("280");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-pivot-save-btn")).toHaveText("Save Pivot");
    await runAxe(page);

    await ctx.close();
  });
});
