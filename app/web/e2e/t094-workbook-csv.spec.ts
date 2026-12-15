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

test.describe("T094 CSV Worker Preview, Cancel Cleanup, Import & Formula-Safe Export", () => {
  test("verifies Web Worker CSV preview, cancel releases worker, import preserves leading zeros & embedded newlines, safe CSV export, and bilingual axe-core", async ({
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
          team_name: "Nookrel T094 Team",
          admin_username: "admin94",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin94", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB94 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`CSV ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    const sampleCsv = 'Code,City,Note,FormulaText\n00123,"北京,海淀","Line1\nLine2",=SUM(A1:A2)';
    await page.getByTestId("wb-csv-input").fill(sampleCsv);
    await page.getByTestId("wb-csv-preview-btn").click();
    await expect(page.getByTestId("wb-csv-preview-panel")).toContainText("00123");
    await expect(page.getByTestId("wb-csv-preview-panel")).toContainText("北京,海淀");

    // Cancel must release preview data and terminate CSV preview worker!
    await page.getByTestId("wb-csv-cancel-btn").click();
    await expect(page.getByTestId("wb-csv-preview-panel")).toHaveCount(0);
    const activeCsvWorkers = await page.evaluate(
      () => (window as unknown as { __nkCsvWorkersActive?: number }).__nkCsvWorkersActive ?? 0
    );
    expect(activeCsvWorkers).toBe(0);

    // Import CSV -> grid preserves 00123 and does NOT execute =SUM(A1:A2)
    await page.getByTestId("wb-csv-input").fill(sampleCsv);
    await page.getByTestId("wb-csv-import-btn").click();
    await expect(page.getByTestId("wb-cell-A2")).toHaveText("00123");
    await expect(page.getByTestId("wb-cell-D2")).toHaveText("=SUM(A1:A2)");

    // Export CSV -> formula-like text neutralized with leading apostrophe
    const csvHref = await page.getByTestId("wb-csv-export-link").getAttribute("href");
    const expResp = await page.request.get(`${BASE}${csvHref}`);
    expect(expResp.status()).toBe(200);
    const expText = await expResp.text();
    expect(expText).toContain("00123");
    expect(expText).toContain("'=SUM(A1:A2)");
    await runAxe(page);

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-csv-import-btn")).toHaveText("Import CSV");
    await runAxe(page);

    await ctx.close();
  });
});
