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

test.describe("T086 Workbook Named Ranges, Ref Relocation & Formula Tracing", () => {
  test("verifies named range creation, evaluation, formula tracing, deletion #NAME? propagation, reload persistence, and bilingual axe-core", async ({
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
          team_name: "Nookrel T086 Team",
          admin_username: "admin86",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin86", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB86 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Refs ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    // Enter A1 = 100, B1 = 0.2
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("100");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("100");

    await page.getByTestId("wb-cell-B1").click();
    await page.getByTestId("wb-formula-input").fill("0.2");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-B1")).toHaveText("0.2");

    // Define named range BonusRate = =Sheet1!$B$1
    await page.getByTestId("wb-nr-name-input").fill("BonusRate");
    await page.getByTestId("wb-nr-expr-input").fill("=Sheet1!$B$1");
    await page.getByTestId("wb-nr-save-btn").click();
    await expect(page.getByTestId("wb-nr-chip-BonusRate")).toBeVisible();

    // Enter C1 = =A1*(1+BonusRate) -> 120
    await page.getByTestId("wb-cell-C1").click();
    await page.getByTestId("wb-formula-input").fill("=A1*(1+BonusRate)");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("120");

    // Trace C1 precedents (must include Sheet1!A1 and Sheet1!B1)
    await page.getByTestId("wb-trace-btn").click();
    await expect(page.getByTestId("wb-trace-summary")).toContainText("Sheet1!A1");
    await expect(page.getByTestId("wb-trace-summary")).toContainText("Sheet1!B1");
    await runAxe(page);

    // Reload and verify named range + C1 value persist
    await page.reload({ waitUntil: "networkidle" });
    await expect(
      page.getByTestId("workbook-editor").or(page.getByTestId("filter-type-workbooks")).first(),
    ).toBeVisible();
    if (await page.getByTestId("filter-type-workbooks").isVisible()) {
      await page.getByTestId("filter-type-workbooks").click();
      await page.locator('[data-testid^="workbook-tab-"]').first().click();
    }
    await expect(page.getByTestId("wb-nr-chip-BonusRate")).toBeVisible();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("120");

    // Delete named range BonusRate -> C1 propagates #NAME?
    await page.getByTestId("wb-nr-del-BonusRate").click();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("#NAME?");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-trace-btn")).toHaveText("Trace Formula");
    await runAxe(page);

    await ctx.close();
  });
});
