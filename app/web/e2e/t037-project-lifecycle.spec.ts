import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T037 project archive, readonly enforcement, restore & delete impact preview", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("archives project (hidden from active list, readonly on open), restores, previews delete impact & soft deletes", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();

    await page.goto("/");
    await page.fill("#nk-setup-token", initToken);
    await page.fill("#nk-setup-team", "LC Team");
    await page.fill("#nk-setup-user", "lc_owner");
    await page.fill("#nk-setup-pwd", "LcOwnerPass!2026");
    await page.getByRole("button", { name: "完成初始化" }).click();
    await page.getByRole("button", { name: "前往登录" }).click();

    await page.fill("#nk-login-id", "lc_owner");
    await page.fill("#nk-login-pwd", "LcOwnerPass!2026");
    await page.getByRole("button", { name: "登录" }).click();
    await expect(page).toHaveURL(/\/projects$/);

    await page.getByTestId("open-create-project-modal").click();
    await page.getByTestId("new-project-name").fill("Ops Archive");
    await page.getByTestId("create-project-submit").click();
    await expect(page.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await page.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid;

    // Open project & archive it
    await page.goto(`/projects/${puid}`);
    await page.getByTestId("archive-project-btn").click();
    await expect(page.getByTestId("view-state-readonly")).toBeVisible();
    await expect(page.getByTestId("home-editor-bar")).toHaveCount(0);

    // Return to /projects -> hidden from active list; toggling Show Archived reveals it
    await page.goto("/projects");
    await expect(page.getByTestId("view-state-empty")).toBeVisible();
    await page.getByTestId("toggle-show-archived").check();
    await expect(page.getByTestId(`project-card-${puid}`)).toBeVisible();

    // Open archived project & restore it
    await page.goto(`/projects/${puid}`);
    await page.getByTestId("restore-project-btn").click();
    await expect(page.getByTestId("home-editor-bar")).toBeVisible();

    // Preview delete impact & soft-delete to recycle bin
    await page.getByTestId("preview-delete-btn").click();
    await expect(page.getByTestId("delete-impact-summary")).toContainText("30");

    // Bilingual + axe-core 0 violations
    await page.addScriptTag({ content: axeSource });
    const zhA11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(zhA11y.violations).toEqual([]);

    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    const enA11y = await page.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(enA11y.violations).toEqual([]);

    await page.getByTestId("soft-delete-btn").click();
    await expect(page).toHaveURL(/\/projects$/);
    await expect(page.getByTestId("view-state-empty")).toBeVisible();

    await ctx.close();
  });
});
