import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T031 four-nav shell, utility bar, breadcrumbs, back state & mobile layout", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("desktop & mobile verify 4 navs, deep refresh, back restore, default home, AI drawer & a11y", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();

    // Bootstrap & login
    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "Nav Team");
    await page.fill("#nk-setup-user", "nav_owner");
    await page.fill("#nk-setup-pwd", "NavOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "nav_owner");
    await page.fill("#nk-login-pwd", "NavOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();

    // 1. Default home is /projects with EXACTLY 4 primary nav links
    await expect(page).toHaveURL(/\/projects$/);
    const navLinks = page.locator('[data-testid="primary-nav"] a');
    await expect(navLinks).toHaveCount(4);
    await expect(navLinks.nth(0)).toHaveText("项目");
    await expect(navLinks.nth(1)).toHaveText("进展");
    await expect(navLinks.nth(2)).toHaveText("动态");
    await expect(navLinks.nth(3)).toHaveText("我自己");

    // 2. Filter input -> open deep detail -> refresh deep link -> Back restores filter & source view
    await page.getByTestId("section-filter-input").fill("server-ops");
    await page.getByTestId("open-deep-detail").click();
    await expect(page).toHaveURL(/\/projects\/detail\/sample$/);
    await expect(page.getByTestId("breadcrumbs")).toContainText("项目");
    await expect(page.getByTestId("breadcrumbs")).toContainText("深层定位视图");

    // Refresh keeps deep link
    await page.reload();
    await expect(page).toHaveURL(/\/projects\/detail\/sample$/);
    await expect(page.getByTestId("deep-detail-view")).toBeVisible();

    // Back restores /projects and filter state
    await page.getByTestId("back-btn").click();
    await expect(page).toHaveURL(/\/projects$/);
    await expect(page.getByTestId("section-filter-input")).toHaveValue("server-ops");

    // 3. Utility bar: AI sidebar open/close preserves focus & route; unconnected tools show honest empty states
    const aiBtn = page.getByTestId("tool-ai");
    await aiBtn.focus();
    await aiBtn.click();
    await expect(page.getByTestId("ai-panel")).toBeVisible();
    await page.getByTestId("close-ai-btn").click();
    await expect(page.getByTestId("ai-panel")).toHaveCount(0);
    await expect(aiBtn).toBeFocused();

    await page.getByTestId("tool-search").click();
    await expect(page.getByTestId("panel-search")).toContainText("尚未接入");

    // 4. Switch default home to "mine", switch language to English, reload "/" -> lands on /mine in English
    await page.getByTestId("tool-avatar").click();
    await page.getByTestId("default-home-mine").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(navLinks.nth(3)).toHaveText("Mine");

    await page.goto("/");
    await expect(page).toHaveURL(/\/mine$/);

    // Desktop axe-core 0 violations
    await page.addScriptTag({ content: axeSource });
    const desktopA11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(desktopA11y.violations).toEqual([]);

    // 5. Mobile viewport (390x844): all 4 navs accessible, AI panel opens full-screen, axe-core 0 violations
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(navLinks).toHaveCount(4);
    await page.getByTestId("tool-ai").click();
    await expect(page.getByTestId("ai-panel")).toBeVisible();
    const box = await page.getByTestId("ai-panel").boundingBox();
    expect(box?.width).toBeGreaterThanOrEqual(380);
    await page.getByTestId("close-ai-btn").click();

    const mobileA11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(mobileA11y.violations).toEqual([]);

    await ctx.close();
  });
});
