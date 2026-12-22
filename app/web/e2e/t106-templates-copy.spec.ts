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

test.describe("T106 Project Templates, Home Templates & Selective Project Copy", () => {
  test("creates project from template, saves home as template, selectively copies project, bilingual + axe 0 violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T106 Team",
          admin_username: "admin106",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    let loggedIn = false;
    for (const candidate of ["admin106", "admin110", "admin111", "admin114", "admin118", "admin"]) {
      const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
        data: { identifier: candidate, password: "AdminPassword123!" },
        headers: { origin },
      });
      if (loginRes.status() === 200) {
        loggedIn = true;
        break;
      }
    }
    expect(loggedIn).toBe(true);

    // 1. Open /projects and verify 6 templates + create project from finance_records template
    await page.goto(`${BASE}/projects`);
    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("create-tab-template").click();
    await expect(page.getByTestId("project-templates-section")).toBeVisible({ timeout: 15000 });
    await expect(page.getByTestId("template-key-select").locator("option")).toHaveCount(6);
    await page.getByTestId("template-key-select").selectOption("finance_records");
    await page.getByTestId("template-project-name").fill("财务模板项目E2E106");
    const tplRespP = page.waitForResponse((r) => r.url().includes("/api/v1/projects/from-template"));
    await page.getByTestId("create-from-template-submit").click();
    const tplResp = await tplRespP;
    expect(tplResp.status(), await tplResp.text()).toBe(201);

    // Navigates into newly created template project home
    await expect(page.getByTestId("home-module-grid")).toBeVisible({ timeout: 15000 });
    const srcUrl = page.url();

    // 2. Save current home layout as a reusable home template
    await page.getByTestId("home-template-name").fill("财务标准主页模板106");
    await page.getByTestId("save-home-template-btn").click();
    await expect(page.getByTestId("home-layout-info")).toBeVisible();

    // 3. Open Selective Copy panel, verify exclusion notice & structure-only defaults, then copy
    await page.getByTestId("open-copy-project-btn").click();
    await expect(page.getByTestId("copy-project-panel")).toBeVisible();
    await expect(page.getByTestId("copy-excluded-notice")).toBeVisible();
    await runAxe(page);

    await page.getByTestId("copy-new-name").fill("财务结构副本E2E106");
    await page.getByTestId("copy-project-submit").click();

    // Navigates to brand-new copied project URL (different UID!)
    await expect(page).not.toHaveURL(srcUrl, { timeout: 15000 });
    await expect(page.getByTestId("home-module-grid")).toBeVisible({ timeout: 15000 });

    // 4. Switch to English & verify bilingual UI + axe 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("open-copy-project-btn")).toContainText("Copy project");
    await page.getByTestId("open-copy-project-btn").click();
    await expect(page.getByTestId("copy-project-submit")).toContainText("Confirm copy");
    await runAxe(page);

    await ctx.close();
  });
});
