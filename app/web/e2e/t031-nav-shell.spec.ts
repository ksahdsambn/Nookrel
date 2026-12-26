import { test, expect, ensureUserAndLoginUi } from "./support/v030";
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

    await ensureUserAndLoginUi(page, {
      initToken,
      teamName: "Nav Team",
      username: "nav_owner",
      password: "NavOwnerPass!2026",
      locale: "zh-CN",
    });

    // 1. Default home is /projects with EXACTLY 4 primary nav links
    await page.goto("/projects");
    await expect(page).toHaveURL(/\/projects$/);
    const navLinks = page.locator('[data-testid="primary-nav"] a');
    await expect(navLinks).toHaveCount(4);
    await expect(navLinks.nth(0)).toHaveText("项目");
    await expect(navLinks.nth(1)).toHaveText("进展");
    await expect(navLinks.nth(2)).toHaveText("动态");
    await expect(navLinks.nth(3)).toHaveText("我自己");

    // 2. Create real project -> open deep project route -> refresh deep link -> return to /projects
    const suf = Date.now().toString(36).slice(-4);
    const projName = `NavProj-${suf}`;
    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill(projName);
    await page.getByTestId("create-project-submit").click();

    await page.getByRole("button", { name: new RegExp(projName) }).first().click();
    await expect(page).toHaveURL(/\/projects\/[^/]+$/);
    await expect(page.getByTestId("project-title")).toContainText(projName);

    // Refresh keeps deep link
    const deepUrl = page.url();
    await page.reload();
    await expect(page).toHaveURL(deepUrl);
    await expect(page.getByTestId("project-title")).toContainText(projName);

    // Navigate back to /projects and verify filter input
    await navLinks.nth(0).click();
    await expect(page).toHaveURL(/\/projects$/);
    await page.getByTestId("section-filter-input").fill(projName);
    await expect(page.getByTestId("project-list")).toContainText(projName);

    // 3. Utility bar: AI sidebar open/close preserves focus & route; global search popover opens cleanly
    const aiBtn = page.getByTestId("topbar-ai-btn");
    await aiBtn.focus();
    await aiBtn.click();
    await expect(page.getByTestId("ai-sidebar")).toBeVisible();
    await page.getByTestId("ai-close-btn").click();
    await expect(page.getByTestId("ai-sidebar")).toHaveCount(0);
    await expect(aiBtn).toBeFocused();

    await page.getByTestId("tool-search").click();
    await expect(page.getByTestId("panel-search")).toBeVisible();
    await page.keyboard.press("Escape");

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

    // 5. Mobile viewport (390x844): all 4 navs accessible, AI sidebar opens, axe-core 0 violations
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(navLinks).toHaveCount(4);
    await page.getByTestId("topbar-ai-btn").click();
    await expect(page.getByTestId("ai-sidebar")).toBeVisible();
    await expect(page.getByTestId("ai-close-btn")).toBeVisible();
    await expect
      .poll(async () => (await page.getByTestId("ai-sidebar").boundingBox())?.width ?? 0)
      .toBeGreaterThanOrEqual(300);
    await page.getByTestId("ai-close-btn").click();

    const mobileA11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(mobileA11y.violations).toEqual([]);

    await ctx.close();
  });
});
