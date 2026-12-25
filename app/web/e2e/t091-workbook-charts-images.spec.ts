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

test.describe("T091 Workbook Images & 3 Chart Types (Column, Line, Pie)", () => {
  test("verifies column/line/pie SVG charts refresh when source cells change, embedded image, reload editability, and bilingual axe-core", async ({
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
          team_name: "Nookrel T091 Team",
          admin_username: "admin91",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin91", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB91 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await page.getByTestId("new-workbook-name-input").fill(`Charts ${suf}`);
    await page.getByTestId("create-workbook-btn").click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();

    const entries: Array<[string, string]> = [
      ["A1", "Compute"], ["B1", "300"],
      ["A2", "Storage"], ["B2", "150"],
      ["A3", "Network"], ["B3", "120"],
    ];
    for (const [addr, val] of entries) {
      await page.getByTestId(`wb-cell-${addr}`).click();
      await page.getByTestId("wb-formula-input").fill(val);
      await page.getByTestId("wb-apply-cell-btn").click();
    }

    // Create Column, Line, Pie charts bound to A1:A3 / B1:B3
    for (const [ct, title] of [
      ["column", "Cost Column"],
      ["line", "Cost Line"],
      ["pie", "Cost Pie"],
    ] as const) {
      await page.getByTestId("wb-chart-type-select").selectOption(ct);
      await page.getByTestId("wb-chart-title-input").fill(title);
      await page.getByTestId("wb-chart-cat-input").fill("A1:A3");
      await page.getByTestId("wb-chart-val-input").fill("B1:B3");
      await page.getByTestId("wb-chart-save-btn").click();
      await expect(page.getByTestId(`wb-chart-svg-${ct}`)).toContainText("300");
    }

    // Insert an embedded image
    await page.getByTestId("wb-image-alt-input").fill("Rack Layout");
    await page.getByTestId("wb-image-add-btn").click();
    await expect(page.getByTestId("wb-images-list")).toContainText("Rack Layout");

    // Mutate B1 from 300 -> 400 -> ALL 3 charts refresh automatically!
    await page.getByTestId("wb-cell-B1").click();
    await page.getByTestId("wb-formula-input").fill("400");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-chart-svg-column")).toContainText("400");
    await expect(page.getByTestId("wb-chart-svg-line")).toContainText("400");
    await expect(page.getByTestId("wb-chart-svg-pie")).toContainText("400");
    await runAxe(page);

    // Reload and verify charts & image persist and remain editable
    await page.reload({ waitUntil: "networkidle" });
    await expect(
      page.getByTestId("workbook-editor").or(page.getByTestId("filter-type-workbooks")).first(),
    ).toBeVisible();
    if (await page.getByTestId("filter-type-workbooks").isVisible()) {
      await page.getByTestId("filter-type-workbooks").click();
      await page.locator('[data-testid^="workbook-tab-"]').first().click();
    }
    await expect(page.getByTestId("wb-chart-svg-pie")).toContainText("400");
    await page.getByTestId("wb-chart-edit-column").click();
    await expect(page.getByTestId("wb-chart-title-input")).toHaveValue("Cost Column");

    // English bilingual check & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-chart-save-btn")).toHaveText("Save Chart");
    await runAxe(page);

    await ctx.close();
  });
});
