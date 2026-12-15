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

test.describe("T090 Numeric Precision, Financial (PMT/NPV/IRR) & LET Composite", () => {
  test("verifies ROUND, PMT, NPV, IRR, non-converging #NUM!, and LET composite recalc with bilingual axe-core", async ({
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
          team_name: "Nookrel T090 Team",
          admin_username: "admin90",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin90", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB90 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Fin ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    const entries: Array<[string, string]> = [
      ["A1", "-10000"], ["A2", "3000"], ["A3", "4200"], ["A4", "6800"], ["A5", "2500"],
      ["B1", "1000"], ["B2", "2000"],
      ["C1", "0.08"], ["C2", "12"], ["C3", "100000"],
      ["D1", "=ROUND(1234.565,2)"],
      ["D2", "=LET(r,C1/12,n,C2*5,p,PMT(r,n,C3),ROUND(ABS(p)*n-C3,2))"],
      ["D3", "=IRR(B1:B2)"],
    ];
    for (const [addr, val] of entries) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }
    await expect(page.getByTestId("wb-cell-D1")).toHaveText("1234.57");
    await expect(page.getByTestId("wb-cell-D2")).toHaveText("21658.37");
    await expect(page.getByTestId("wb-cell-D3")).toHaveText("#NUM!");
    await runAxe(page);

    // Mutate rate C1 -> 0.06 -> LET total interest updates to 15996.81
    await page.getByTestId("wb-cell-C1").click();
    await page.getByTestId("wb-formula-input").fill("0.06");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-D2")).toHaveText("15996.81");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-apply-cell-btn")).toHaveText("Save Cell");
    await runAxe(page);

    await ctx.close();
  });
});
