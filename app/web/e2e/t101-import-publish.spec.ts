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

test.describe("T101 Import Publish, Partial Valid, Error CSV & Rollback", () => {
  test("publishes valid rows, rolls back batch, and passes bilingual axe-core", async ({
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
          team_name: "Nookrel T101 Team",
          admin_username: "admin101",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin101", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `PUB101 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    const csvText = ["Code,Qty", "00101,10", "00102,20"].join("\n");

    await page.goto(`${BASE}/projects/${projectUid}/files`, { waitUntil: "networkidle" });
    await page.getByTestId("file-upload-input").setInputFiles({
      name: `pub_${suf}.csv`,
      mimeType: "text/csv",
      buffer: Buffer.from(csvText, "utf8"),
    });
    await expect(page.getByText(`pub_${suf}.csv`)).toBeVisible({ timeout: 15_000 });
    await page.getByRole("button", { name: `pub_${suf}.csv` }).click();

    await page.getByTestId("exchange-create-import-session-btn").click();
    await page.getByTestId("exchange-inspect-import-btn").click();
    await expect(page.getByTestId("exchange-save-mapping-btn")).toBeVisible();
    await page.getByTestId("exchange-save-mapping-btn").click();
    await page.getByTestId("exchange-generate-plan-btn").click();
    await expect(page.getByTestId("exchange-publish-btn")).toBeVisible();

    await page.getByTestId("exchange-publish-btn").click();
    await expect(page.getByTestId("exchange-publish-report")).toBeVisible();
    await expect(page.getByTestId("exchange-report-title")).toContainText("数据表导入完成报告");
    await expect(page.getByTestId("exchange-report-summary")).toContainText("新建 2 条");
    await runAxe(page);

    // Rollback batch
    await page.getByTestId("exchange-rollback-btn").click();
    await expect(page.getByTestId("exchange-rollback-summary")).toContainText("已回滚 2 条");

    // Live switch to English & verify axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("exchange-publish-btn")).toContainText("Confirm & Publish Import");
    await runAxe(page);

    await ctx.close();
  });
});
