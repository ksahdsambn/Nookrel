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

    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin106", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(loginRes.status()).toBe(200);

    // 1. Open /projects and verify 6 template cards + create project from finance_records template
    const suf = Date.now().toString(36).slice(-4);
    await page.goto(`${BASE}/projects`);
    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("create-tab-template").click();
    const tplSection = page.getByTestId("project-templates-section");
    await expect(tplSection).toBeVisible({ timeout: 15000 });
    const tplCards = tplSection.locator(".nk-tpl-card");
    await expect(tplCards).toHaveCount(6);
    await tplCards.filter({ hasText: /财务|Finance/i }).first().click();
    await page.getByTestId("template-project-name").fill(`财务模板项目_${suf}`);
    const tplRespP = page.waitForResponse((r) => r.url().includes("/api/v1/projects/from-template"));
    await page.getByTestId("create-from-template-submit").click();
    const tplResp = await tplRespP;
    expect(tplResp.status(), await tplResp.text()).toBe(201);

    // Navigates into newly created template project home
    await expect(page.getByTestId("home-module-grid")).toBeVisible({ timeout: 15000 });
    const srcUrl = page.url();

    // 2. Toggle home editor bar and save current home layout as a reusable home template
    await page.getByTestId("toggle-home-edit-btn").click();
    await page.getByTestId("home-template-name").fill(`财务主页模板_${suf}`);
    await page.getByTestId("save-home-template-btn").click();
    await expect(page.getByTestId("home-layout-info")).toBeVisible();

    // 3. Open Selective Copy panel via project-more-btn, verify exclusion notice, then copy
    await page.getByTestId("project-more-btn").click();
    await page.getByTestId("open-copy-project-btn").click();
    await expect(page.getByTestId("copy-project-panel")).toBeVisible();
    await expect(page.getByTestId("copy-excluded-notice")).toBeVisible();
    await runAxe(page);

    await page.getByTestId("copy-new-name").fill(`财务结构副本_${suf}`);
    await page.getByTestId("copy-project-submit").click();

    // Navigates to brand-new copied project URL (different UID!)
    await expect(page).not.toHaveURL(srcUrl, { timeout: 15000 });
    await expect(page.getByTestId("home-module-grid")).toBeVisible({ timeout: 15000 });

    // 4. Switch to English & verify bilingual UI + axe 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await page.getByTestId("project-more-btn").click();
    await expect(page.getByTestId("open-copy-project-btn")).toContainText("Copy project");
    await page.getByTestId("open-copy-project-btn").click();
    await expect(page.getByTestId("copy-project-submit")).toContainText("Confirm copy");
    await runAxe(page);

    await ctx.close();
  });
});
