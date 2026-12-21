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

test.describe("T088 Lookup, Reference & Dynamic Array Spill", () => {
  test("verifies XLOOKUP, FILTER spill, and #SPILL! blocker conflict + resolution with bilingual axe-core", async ({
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
          team_name: "Nookrel T088 Team",
          admin_username: "admin88",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin88", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB88 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Dyn ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    const entries: Array<[string, string]> = [
      ["A1", "A100"], ["B1", "120"],
      ["A2", "B200"], ["B2", "45.5"],
      ["A3", "C300"], ["B3", "88"],
      ["C1", '=XLOOKUP("C300",A1:A3,B1:B3,"MISS")'],
      ["D1", '=FILTER(A1:A3,B1:B3>=50,"EMPTY")'],
      ["E2", "BLOCKER"],
      ["E1", "=SEQUENCE(3,1,10,5)"],
    ];
    for (const [addr, val] of entries) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("88");
    await expect(page.getByTestId("wb-cell-D1")).toHaveText("A100");
    await expect(page.getByTestId("wb-cell-D2")).toHaveText("C300");
    await expect(page.getByTestId("wb-cell-E1")).toHaveText("#SPILL!");
    await runAxe(page);

    // Clear E2 BLOCKER -> E1:E3 spills 10, 15, 20!
    await page.getByTestId("wb-cell-E2").click();
    await page.getByTestId("wb-formula-input").fill("");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-E1")).toHaveText("10");
    await expect(page.getByTestId("wb-cell-E2")).toHaveText("15");
    await expect(page.getByTestId("wb-cell-E3")).toHaveText("20");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-apply-cell-btn")).toHaveText("Save Cell");
    await runAxe(page);

    await ctx.close();
  });
});
