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

test.describe("T099 Import Inspection, Field Type Inference & Mapping", () => {
  test("inspects CSV with leading zeros/currency/percent/scientific/dates, saves mapping in bilingual UI, and passes axe-core", async ({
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
          team_name: "Nookrel T099 Team",
          admin_username: "admin99",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin99", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;

    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `INF99 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    const csvText = [
      "AssetID,Phone,MonthlyUSD,Discount,SciMetric,RenewDate",
      "00101,+86-13800138000,$30.00,12.5%,1.23E+05,2026-12-20",
      "110101199001011234,010-88886666,$45.50,5%,4.5e-2,2026-12-25",
    ].join("\n");

    await page.goto(`${BASE}/projects/${projectUid}/files`, { waitUntil: "networkidle" });
    await page.getByTestId("file-upload-input").setInputFiles({
      name: `infer_${suf}.csv`,
      mimeType: "text/csv",
      buffer: Buffer.from(csvText, "utf8"),
    });
    await expect(page.getByText(`infer_${suf}.csv`)).toBeVisible({ timeout: 15_000 });
    await page.getByRole("button", { name: `infer_${suf}.csv` }).click();

    await page.getByTestId("exchange-create-import-session-btn").click();
    await expect(page.getByTestId("exchange-inspect-import-btn")).toBeVisible();

    await page.getByTestId("exchange-inspect-import-btn").click();
    await expect(page.getByTestId("exchange-inspection-panel")).toBeVisible();
    await expect(page.getByTestId("exchange-region-CSV")).toContainText("AssetID");
    await expect(page.getByTestId("exchange-region-CSV")).toContainText("currency");
    await expect(page.getByTestId("exchange-region-CSV")).toContainText("percent");
    await runAxe(page);

    await page.getByTestId("exchange-save-mapping-btn").click();
    await expect(page.getByTestId("exchange-import-session-status")).toContainText("configured");

    // Live switch to English & verify bilingual UI + axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("exchange-inspect-import-btn")).toContainText("Inspect Sheets");
    await expect(page.getByTestId("exchange-save-mapping-btn")).toContainText("Save Mapping Config");
    await runAxe(page);

    await ctx.close();
  });
});
