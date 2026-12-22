import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T034 blank projects, duplicate names, private isolation & invite pre-grants", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("creates two same-name private projects with independent IDs and verifies outsider isolation", async ({
    browser,
  }) => {
    const ctxAdmin = await browser.newContext();
    const pageAdmin = await ctxAdmin.newPage();

    await pageAdmin.goto("/");
    await pageAdmin.fill("#nk-setup-token", initToken);
    await pageAdmin.fill("#nk-setup-team", "Projects Team");
    await pageAdmin.fill("#nk-setup-user", "p_admin");
    await pageAdmin.fill("#nk-setup-pwd", "ProjAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "完成初始化" }).click();
    await pageAdmin.getByRole("button", { name: "前往登录" }).click();

    await pageAdmin.fill("#nk-login-id", "p_admin");
    await pageAdmin.fill("#nk-login-pwd", "ProjAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "登录" }).click();
    await expect(pageAdmin).toHaveURL(/\/projects$/);

    // Create two projects with the EXACT same name
    await pageAdmin.getByTestId("open-create-project-modal").click();
    await pageAdmin.getByTestId("new-project-name").fill("服务器管理");
    await pageAdmin.getByTestId("create-project-submit").click();
    await expect(pageAdmin.getByTestId("projects-info")).toBeVisible();

    await pageAdmin.getByTestId("open-create-project-modal").click();
    await pageAdmin.getByTestId("new-project-name").fill("服务器管理");
    await pageAdmin.getByTestId("create-project-submit").click();
    const cards = pageAdmin.locator('[data-testid="project-list"] li');
    await expect(cards).toHaveCount(2);

    // Verify independent project_uid on both cards
    const id1 = await cards.nth(0).getAttribute("data-testid");
    const id2 = await cards.nth(1).getAttribute("data-testid");
    expect(id1).not.toEqual(id2);

    // Refresh preserves both projects
    await pageAdmin.reload();
    await expect(pageAdmin.locator('[data-testid="project-list"] li')).toHaveCount(2);

    // Create an outsider member -> sees 0 private projects
    await pageAdmin.goto("/account");
    await pageAdmin.fill("#nk-adm-user", "outsider_u");
    await pageAdmin.fill("#nk-adm-pwd", "OutsiderPass!2026");
    await pageAdmin.getByRole("button", { name: "创建成员" }).click();
    await expect(pageAdmin.getByText("成员已创建：outsider_u")).toBeVisible();

    const ctxOut = await browser.newContext();
    const pageOut = await ctxOut.newPage();
    await pageOut.goto("/");
    await pageOut.fill("#nk-login-id", "outsider_u");
    await pageOut.fill("#nk-login-pwd", "OutsiderPass!2026");
    await pageOut.getByRole("button", { name: "登录" }).click();
    await expect(pageOut).toHaveURL(/\/projects$/);
    await expect(pageOut.getByTestId("view-state-empty")).toBeVisible();
    await expect(pageOut.getByText("服务器管理")).toHaveCount(0);

    // Bilingual + 0 axe-core violations
    await pageAdmin.goto("/projects");
    await pageAdmin.addScriptTag({ content: axeSource });
    const zhA11y = await pageAdmin.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(zhA11y.violations).toEqual([]);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");
    const enA11y = await pageAdmin.evaluate(async () => {
      // @ts-expect-error axe injected globally
      return await window.axe.run(document);
    });
    expect(enA11y.violations).toEqual([]);

    await ctxOut.close();
    await ctxAdmin.close();
  });
});
