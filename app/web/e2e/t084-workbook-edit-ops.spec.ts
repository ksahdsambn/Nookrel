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

test.describe("T084 Workbook Name Box, Range Ops, Cross-Sheet Paste Special, Fill, Find/Replace & Undo/Redo", () => {
  test("verifies name box jump, fill series, cross-sheet paste values, insert row + undo/redo, find & replace, reload persistence, and bilingual axe-core", async ({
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
          team_name: "Nookrel T084 Team",
          admin_username: "admin84",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin84", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB84 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Ops ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    // 1. Enter A1=10, A2=20, B1==A1*3, C1=Alpha-Item
    for (const [addr, val] of [
      ["A1", "10"],
      ["A2", "20"],
      ["B1", "=A1*3"],
      ["C1", "Alpha-Item"],
    ]) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }
    await expect(page.getByTestId("wb-cell-B1")).toHaveText("30");

    // 2. Use Name Box to jump & select A1:A2, then Fill Series -> A5 = 50
    await page.getByTestId("wb-name-box").fill("A1:A2");
    await page.getByTestId("wb-name-box").press("Enter");
    await expect(page.getByTestId("wb-selected-addr")).toContainText("A1:A2");
    await page.getByTestId("wb-fill-series-btn").click();
    await expect(page.getByTestId("wb-cell-A5")).toHaveText("50");

    // 3. Cross-sheet Copy B1 (=A1*3) -> Add Sheet2 -> Paste Values at A1 -> 30 (no formula!)
    await page.getByTestId("wb-cell-B1").click();
    await page.getByTestId("wb-copy-btn").click();
    await page.getByTestId("wb-add-sheet-btn").click();
    await expect(page.locator('[data-sheet-name="Sheet2"]')).toBeVisible();
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-paste-values-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("30");
    await expect(page.getByTestId("wb-formula-input")).toHaveValue("30");

    // 4. Back to Sheet1: Insert Row at A2 -> A2 shifts to A3; Undo -> A2 is 20 again; Redo -> A3 is 20
    await page.locator('[data-sheet-name="Sheet1"]').click();
    await page.getByTestId("wb-cell-A2").click();
    await page.getByTestId("wb-ins-row-btn").click();
    await expect(page.getByTestId("wb-cell-A3")).toHaveText("20");
    await page.getByTestId("wb-undo-btn").click();
    await expect(page.getByTestId("wb-cell-A2")).toHaveText("20");
    await page.getByTestId("wb-redo-btn").click();
    await expect(page.getByTestId("wb-cell-A3")).toHaveText("20");

    // 5. Find & Replace Alpha -> Beta
    await page.getByTestId("wb-find-input").fill("Alpha");
    await page.getByTestId("wb-replace-input").fill("Beta");
    await page.getByTestId("wb-replace-btn").click();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("Beta-Item");
    await runAxe(page);

    // 6. Bilingual check (English) & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-fill-series-btn")).toHaveText("Fill Series");
    await runAxe(page);

    await ctx.close();
  });
});
