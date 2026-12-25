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

test.describe("T083 Workbook Sheet Management (Add, Duplicate, Rename, Reorder, Hide, Color, Delete Impact)", () => {
  test("verifies all sheet actions, last-visible guard, independent copy, stable sheet_uid link after reorder, delete impact preview, and bilingual axe-core", async ({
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
          team_name: "Nookrel T083 Team",
          admin_username: "admin83",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin83", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(loginRes.status()).toBe(200);
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB83 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("open-create-menu-btn").click();
    await page.getByTestId("new-workbook-name-input").fill(`Sheets ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    // 1. Last visible sheet cannot be deleted or hidden
    await page.getByTestId("wb-sheet-menu-btn").click();
    await page.getByTestId("wb-sheet-delete-btn").click();
    await expect(page.getByTestId("wb-sheet-delete-blocked")).toBeVisible();
    await page.getByTestId("wb-sheet-delete-cancel-btn").click();

    await page.getByTestId("wb-sheet-menu-btn").click();
    await page.getByTestId("wb-sheet-hide-btn").click();
    await expect(page.getByTestId("wb-error")).toBeVisible();

    // 2. Put 42 in Sheet1!A1, add Sheet2, rename to Summary, reference =Sheet1!A1*2
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("42");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("42");

    await page.getByTestId("wb-add-sheet-btn").click();
    await expect(page.locator('[data-sheet-name="Sheet2"]')).toBeVisible();
    await page.getByTestId("wb-sheet-menu-btn").click();
    await page.getByTestId("wb-sheet-rename-open-btn").click();
    await page.getByTestId("wb-sheet-rename-input").fill("Summary");
    await page.getByTestId("wb-sheet-rename-btn").click();
    await expect(page.locator('[data-sheet-name="Summary"]')).toBeVisible();
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("=Sheet1!A1*2");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("84");

    // 3. Switch back to Sheet1, set green tab color via sheet menu, duplicate it, edit copy -> original untouched
    await page.locator('[data-sheet-name="Sheet1"]').click();
    await page.getByTestId("wb-sheet-menu-btn").click();
    await page.getByRole("menuitem", { name: /绿色|Green/i }).click();
    await page.getByTestId("wb-sheet-menu-btn").click();
    await page.getByTestId("wb-sheet-dup-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("42");
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("999");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("999");

    // 4. Move copy left (reorder) and verify Sheet1 still holds 42
    await page.getByTestId("wb-sheet-menu-btn").click();
    await page.getByTestId("wb-sheet-left-btn").click();
    await page.locator('[data-sheet-name="Sheet1"]').click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("42");

    // 5. Delete preview on Sheet1 lists Summary!A1 reference impact
    await page.getByTestId("wb-sheet-menu-btn").click();
    await page.getByTestId("wb-sheet-delete-btn").click();
    await expect(page.getByTestId("wb-sheet-delete-refs-summary")).toBeVisible();
    await expect(page.getByTestId("wb-sheet-delete-modal")).toContainText("Summary!A1");
    await runAxe(page);
    await page.getByTestId("wb-sheet-delete-confirm-btn").click();

    // 6. Summary!A1 is now #REF!
    await page.locator('[data-sheet-name="Summary"]').click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("#REF!");

    // 7. Switch to English & axe-core 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-add-sheet-btn")).toHaveAttribute(
      "aria-label",
      /Add Sheet/i,
    );
    await runAxe(page);

    await ctx.close();
  });
});
