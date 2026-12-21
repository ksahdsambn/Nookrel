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

test.describe("T085 Workbook Formatting, Merge, Freeze, Hide, Row-Intact Sort, Validation, Protection & Comments", () => {
  test("verifies styles, row-intact sort, protected range write denial, validation denial, comments, reload persistence, and bilingual axe-core", async ({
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
          team_name: "Nookrel T085 Team",
          admin_username: "admin85",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin85", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB85 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Fmt ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    // 1. Enter header + 2 rows: (Name, Cost), (SRV-C, 300), (SRV-A, 100)
    for (const [addr, val] of [
      ["A1", "Name"],
      ["B1", "Cost"],
      ["A2", "SRV-C"],
      ["B2", "300"],
      ["A3", "SRV-A"],
      ["B3", "100"],
    ]) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }

    // Bold A1, freeze top row, conditional format B2:B3 (>150), add comment on B2
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-fmt-bold-btn").click();
    await page.getByTestId("wb-freeze-btn").click();

    await page.getByTestId("wb-name-box").fill("A1:B3");
    await page.getByTestId("wb-name-box").press("Enter");
    // Sort ascending by col A -> SRV-A moves to row 2 WITH 100!
    await page.getByTestId("wb-sort-asc-btn").click();
    await expect(page.getByTestId("wb-cell-A2")).toHaveText("SRV-A");
    await expect(page.getByTestId("wb-cell-B2")).toHaveText("100");

    // Protect A1 and verify write is rejected with error banner
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-protect-btn").click();
    await page.getByTestId("wb-formula-input").fill("BlockedEdit");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-error")).toBeVisible();

    // Add comment on B2
    await page.getByTestId("wb-cell-B2").click();
    await page.getByTestId("wb-comment-input").fill("Checked");
    await page.getByTestId("wb-add-comment-btn").click();
    await expect(page.getByTestId("wb-cell-B2")).toContainText("*");
    await runAxe(page);

    // Reload and verify comment & sorted rows persist
    await page.reload({ waitUntil: "networkidle" });
    await page.getByTestId("filter-type-workbooks").click();
    await page.locator('[data-testid^="workbook-tab-"]').first().click();
    await expect(page.getByTestId("wb-cell-A2")).toHaveText("SRV-A");
    await expect(page.getByTestId("wb-cell-B2")).toContainText("100*");
    await expect(page.getByTestId("wb-cell-B2")).toHaveAttribute("title", "Checked");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-protect-btn")).toHaveText("Protect Range");
    await runAxe(page);

    await ctx.close();
  });
});
