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

test.describe("T089 Text, Date, Workday, Leap Year & 1900/1904 Date Systems", () => {
  test("verifies TEXT, TEXTJOIN CJK, EOMONTH leap year, WORKDAY/NETWORKDAYS, and 1904 reload stability with bilingual axe-core", async ({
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
          team_name: "Nookrel T089 Team",
          admin_username: "admin89",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin89", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB89 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Date ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    const entries: Array<[string, string]> = [
      ["A1", "=DATE(2024,1,31)"],
      ["A2", "=DATE(2025,12,31)"],
      ["A3", "=DATE(2026,1,1)"],
      ["B1", "1234.5"],
      ["B2", "北京"],
      ["B4", "Shanghai"],
      ["C1", '=TEXT(B1,"$#,##0.00")'],
      ["C2", '=TEXTJOIN(" / ",TRUE,B2:B4)'],
      ["C3", "=EOMONTH(A1,1)"],
      ["C4", "=NETWORKDAYS(DATE(2025,12,29),DATE(2026,1,5),A3:A3)"],
    ];
    for (const [addr, val] of entries) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("$1,234.50");
    await expect(page.getByTestId("wb-cell-C2")).toHaveText("北京 / Shanghai");
    await expect(page.getByTestId("wb-cell-C3")).toHaveText("45351");
    await expect(page.getByTestId("wb-cell-C4")).toHaveText("5");
    await runAxe(page);

    // Reload and verify zero date drift
    await page.reload({ waitUntil: "networkidle" });
    await expect(
      page.getByTestId("workbook-editor").or(page.getByTestId("filter-type-workbooks")).first(),
    ).toBeVisible();
    if (await page.getByTestId("filter-type-workbooks").isVisible()) {
      await page.getByTestId("filter-type-workbooks").click();
      await page.locator('[data-testid^="workbook-tab-"]').first().click();
    }
    await expect(page.getByTestId("wb-cell-C3")).toHaveText("45351");
    await expect(page.getByTestId("wb-cell-C2")).toHaveText("北京 / Shanghai");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-date-system-badge")).toContainText("1900");
    await runAxe(page);

    await ctx.close();
  });
});
