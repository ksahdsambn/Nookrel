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

test.describe("T102 Authorized Table Export & View-to-Workbook Snapshot", () => {
  test("exports CSV, XLSX, and independent workbook snapshot with bilingual conversion notes and axe-core 0 violations", async ({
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
          team_name: "Nookrel T102 Team",
          admin_username: "admin102",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin102", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `EXP102 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    const tblRes = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
      data: {
        name: `Assets102_${suf}`,
        fields: [
          { name: "Code", field_type: "text", is_primary: true },
          { name: "FormulaText", field_type: "text" },
        ],
      },
      headers: { origin, "x-csrf-token": csrf },
    });
    const tblJson = await tblRes.json();
    const tableUid = tblJson.table.table_uid as string;
    const fCode = tblJson.table.fields[0].field_uid as string;
    const fFormula = tblJson.table.fields[1].field_uid as string;

    await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`, {
      data: { values: { [fCode]: "00101", [fFormula]: "=1+1" } },
      headers: { origin, "x-csrf-token": csrf },
    });

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await expect(page.getByTestId("table-export-toolbar")).toBeVisible({ timeout: 15_000 });

    // Export CSV in zh-CN
    await page.getByTestId("table-export-csv-btn").click();
    await expect(page.getByTestId("table-export-notes-panel")).toBeVisible();
    await expect(page.getByTestId("table-export-notes-panel")).toContainText("公式注入防护");
    await runAxe(page);

    // Snapshot to Workbook
    await page.getByTestId("table-export-wb-btn").click();
    await expect(page.getByTestId("table-export-wb-uid")).toBeVisible();
    const wbUid = (await page.getByTestId("table-export-wb-uid").textContent())?.trim();
    expect(wbUid).toMatch(/^wb_/);

    // Live switch to English & export XLSX
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("table-export-xlsx-btn")).toContainText("Export XLSX");
    await page.getByTestId("table-export-xlsx-btn").click();
    await expect(page.getByTestId("table-export-notes-panel")).toContainText("Formula injection neutralized");
    await runAxe(page);

    await ctx.close();
  });
});
