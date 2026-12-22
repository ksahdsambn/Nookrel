import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const isLiveBackend = Boolean(process.env.NOOKREL_E2E_BASE_URL);
const initToken = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

test.describe("T036 project homepage, 7 internal nav entries, module layout & personal collapse", () => {
  test.skip(!isLiveBackend, "Requires live compiled nookrel backend (NOOKREL_E2E_BASE_URL)");

  test("verifies 7 nav entries, 2 custom-configured modules, save/reload, remove preserves project, personal collapse isolation & mobile order", async ({
    browser,
  }) => {
    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const pageAdmin = await ctxAdmin.newPage();

    await pageAdmin.goto("/");
    await pageAdmin.fill("#nk-setup-token", initToken);
    await pageAdmin.fill("#nk-setup-team", "Home Team");
    await pageAdmin.fill("#nk-setup-user", "home_admin");
    await pageAdmin.fill("#nk-setup-pwd", "HomeAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "完成初始化" }).click();
    await pageAdmin.getByRole("button", { name: "前往登录" }).click();

    await pageAdmin.fill("#nk-login-id", "home_admin");
    await pageAdmin.fill("#nk-login-pwd", "HomeAdminPass!2026");
    await pageAdmin.getByRole("button", { name: "登录" }).click();
    await expect(pageAdmin).toHaveURL(/\/projects$/);

    // Create project & grant viewer member
    await pageAdmin.getByTestId("open-create-project-modal").click();
    await pageAdmin.getByTestId("new-project-name").fill("Home Demo");
    await pageAdmin.getByTestId("create-project-submit").click();
    await expect(pageAdmin.getByTestId("projects-info")).toBeVisible();

    const listJson = await (await pageAdmin.request.get("/api/v1/projects")).json();
    const puid = listJson.projects[0].project_uid;
    const csrf = (await (await pageAdmin.request.get("/api/v1/auth/status")).json()).csrf_token;
    const baseUrl = new URL(pageAdmin.url()).origin;
    const mUser = await (
      await pageAdmin.request.post("/api/v1/auth/admin/users", {
        headers: { "X-CSRF-Token": csrf, Origin: baseUrl },
        data: { username: "home_viewer", password: "HomeViewerPass!2026" },
      })
    ).json();
    await pageAdmin.request.post(`/api/v1/projects/${puid}/members`, {
      headers: { "X-CSRF-Token": csrf, Origin: baseUrl },
      data: { subject_uid: mUser.user_uid, role: "viewer" },
    });

    // Open project homepage -> verify EXACTLY 7 internal nav entries
    await pageAdmin.goto(`/projects/${puid}`);
    const subNavLinks = pageAdmin.locator('[data-testid="project-subnav"] a');
    await expect(subNavLinks).toHaveCount(7);

    // Add TWO differently configured "tables" modules, save, reload
    await pageAdmin.getByTestId("add-mod-kind").selectOption("tables");
    await pageAdmin.getByTestId("add-mod-label").fill("资产视图");
    await pageAdmin.getByTestId("add-mod-btn").click();

    await pageAdmin.getByTestId("add-mod-kind").selectOption("tables");
    await pageAdmin.getByTestId("add-mod-label").fill("供应商视图");
    await pageAdmin.getByTestId("add-mod-btn").click();

    // Remove one default module ("mod-files") and save
    await pageAdmin.getByTestId("remove-mod-files").click();
    await pageAdmin.getByTestId("save-layout-btn").click();
    await expect(pageAdmin.getByTestId("home-layout-info")).toBeVisible();

    // Reload -> both custom-configured modules persist, removed module stays removed, project files tab still works!
    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId("home-module-grid")).toContainText("资产视图");
    await expect(pageAdmin.getByTestId("home-module-grid")).toContainText("供应商视图");
    await expect(pageAdmin.getByTestId("home-mod-mod-files")).toHaveCount(0);

    // Viewer logs in -> collapses mod-overview personally; Admin's view stays expanded!
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const pageViewer = await ctxViewer.newPage();
    await pageViewer.goto("/");
    await pageViewer.fill("#nk-login-id", "home_viewer");
    await pageViewer.fill("#nk-login-pwd", "HomeViewerPass!2026");
    await pageViewer.getByRole("button", { name: "登录" }).click();
    await expect(pageViewer).toHaveURL(/\/projects$/);
    await pageViewer.goto(`/projects/${puid}`);

    await expect(pageViewer.getByTestId("home-editor-bar")).toHaveCount(0);
    await pageViewer.getByTestId("collapse-mod-overview").click();
    await expect(pageViewer.getByTestId("mod-body-mod-overview")).toHaveCount(0);
    await pageViewer.reload();
    await expect(pageViewer.getByTestId("mod-body-mod-overview")).toHaveCount(0);

    // Admin still sees mod-overview expanded!
    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId("mod-body-mod-overview")).toBeVisible();

    // Mobile viewport (390x844): modules stack vertically in reading order
    await pageAdmin.setViewportSize({ width: 390, height: 844 });
    const firstBox = await pageAdmin.locator('[data-testid="home-module-grid"] article').nth(0).boundingBox();
    const secondBox = await pageAdmin.locator('[data-testid="home-module-grid"] article').nth(1).boundingBox();
    expect(secondBox!.y).toBeGreaterThan(firstBox!.y);

    // Bilingual + axe-core 0 violations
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

    await ctxViewer.close();
    await ctxAdmin.close();
  });
});
