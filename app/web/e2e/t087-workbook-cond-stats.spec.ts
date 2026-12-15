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

test.describe("T087 Conditional, Logical, Error & Multi-Criteria Stats", () => {
  test("verifies IFS, SUMIFS, SUMPRODUCT, and SUBTOTAL(109) reacting to hide/unhide rows with bilingual axe-core", async ({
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
          team_name: "Nookrel T087 Team",
          admin_username: "admin87",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin87", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB87 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Stats ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    const entries: Array<[string, string]> = [
      ["A1", "Eng"], ["B1", "120.5"],
      ["A2", "Ops"], ["B2", "200"],
      ["A3", "Eng"], ["B3", "60"],
      ["C1", '=IFS(B1>=200,"H",B1>=100,"M",TRUE,"L")'],
      ["C2", '=SUMIFS(B1:B3,A1:A3,"Eng")'],
      ["C3", '=SUMPRODUCT((A1:A3="Eng")*B1:B3)'],
      ["D1", "=SUBTOTAL(109,B1:B3)"],
    ];
    for (const [addr, val] of entries) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("M");
    await expect(page.getByTestId("wb-cell-C2")).toHaveText("180.5");
    await expect(page.getByTestId("wb-cell-C3")).toHaveText("180.5");
    await expect(page.getByTestId("wb-cell-D1")).toHaveText("380.5");

    // Hide row 2 (Ops, 200) -> SUBTOTAL(109, B1:B3) drops from 380.5 to 180.5!
    await page.getByTestId("wb-cell-A2").click();
    await page.getByTestId("wb-hide-row-btn").click();
    await expect(page.getByTestId("wb-cell-D1")).toHaveText("180.5");
    await runAxe(page);

    // Show all rows -> SUBTOTAL(109, B1:B3) restores to 380.5!
    await page.getByTestId("wb-show-rows-btn").click();
    await expect(page.getByTestId("wb-cell-D1")).toHaveText("380.5");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-show-rows-btn")).toHaveText("Show All Rows");
    await runAxe(page);

    await ctx.close();
  });
});
