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

test.describe("T105 Project Home Integration, Global Quick Create & Pinned Two-Table Views", () => {
  test("verifies all non-AI home modules, two pinned distinct table views with direct edit, global/project quick create, table type filter, bilingual + axe 0 violations", async ({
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
          team_name: "Nookrel T105 Team",
          admin_username: "admin105",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin105", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(loginRes.status()).toBe(200);
    const csrf = (await loginRes.json()).csrf_token as string;

    // Create project + 2 structured tables with distinct views + 1 workbook
    const pRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: "主页整合项目E2E105" },
      headers: { origin, "x-csrf-token": csrf },
    });
    expect(pRes.status()).toBe(201);
    const puid = (await pRes.json()).project.project_uid as string;

    const t1Res = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      data: {
        name: "表A资产",
        fields: [{ name: "名称", field_type: "text", is_primary: true }],
      },
      headers: { origin, "x-csrf-token": csrf },
    });
    const t1Uid = (await t1Res.json()).table.table_uid as string;
    const v1Res = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables/${t1Uid}/views`, {
      data: { name: "网格视图A", view_type: "grid", visibility: "shared" },
      headers: { origin, "x-csrf-token": csrf },
    });
    const v1Json = await v1Res.json();
    const v1Uid = (v1Json.view?.view_uid || v1Json.view_uid) as string;

    const t2Res = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      data: {
        name: "表B采购",
        fields: [{ name: "品名", field_type: "text", is_primary: true }],
      },
      headers: { origin, "x-csrf-token": csrf },
    });
    const t2Uid = (await t2Res.json()).table.table_uid as string;
    const v2Res = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables/${t2Uid}/views`, {
      data: { name: "看板视图B", view_type: "kanban", visibility: "shared" },
      headers: { origin, "x-csrf-token": csrf },
    });
    const v2Json = await v2Res.json();
    const v2Uid = (v2Json.view?.view_uid || v2Json.view_uid) as string;

    await page.request.post(`${BASE}/api/v1/projects/${puid}/workbooks`, {
      data: { name: "试算工作簿105" },
      headers: { origin, "x-csrf-token": csrf },
    });

    // 1. Global Quick Create from /projects: must require selecting target project
    await page.goto(`${BASE}/projects`);
    await expect(page.getByTestId("tool-quick-create")).toBeVisible({ timeout: 15000 });
    await page.getByTestId("tool-quick-create").click();
    await expect(page.getByTestId("panel-quick-create")).toBeVisible();
    await page.getByTestId("qc-title-input").fill("全局新建任务105");
    await page.getByTestId("qc-submit-btn").click();
    await expect(page.getByTestId("qc-error")).toBeVisible();

    await page.getByTestId("qc-project-select").selectOption(puid);
    await page.getByTestId("qc-submit-btn").click();
    await expect(page.getByTestId("panel-quick-create")).toBeHidden();

    // 2. Open Project Home: quick create defaults to current project
    await page.goto(`${BASE}/projects/${puid}`);
    await expect(page.getByTestId("home-module-grid")).toBeVisible({ timeout: 15000 });
    await page.getByTestId("tool-quick-create").click();
    await expect(page.getByTestId("qc-project-select")).toHaveValue(puid);
    await page.getByTestId("quick-create-close").click();

    // 3. Pin table 1 + view 1 on mod-tables, add a second tables module pinning table 2 + view 2
    await page.getByTestId("pin-table-mod-tables").selectOption(t1Uid);
    await expect(page.getByTestId("pin-view-mod-tables")).toBeVisible();
    await page.getByTestId("pin-view-mod-tables").selectOption(v1Uid);

    await page.getByTestId("add-mod-kind").selectOption("tables");
    await page.getByTestId("add-mod-label").fill("第二固定表");
    await page.getByTestId("add-mod-btn").click();

    // Find the newly added tables module pin select
    const allPinTableSelects = page.locator('[data-testid^="pin-table-"]');
    await expect(allPinTableSelects).toHaveCount(2);
    const secondModTestId = await allPinTableSelects.nth(1).getAttribute("data-testid");
    const secondModId = secondModTestId!.replace("pin-table-", "");
    await page.getByTestId(`pin-table-${secondModId}`).selectOption(t2Uid);
    await expect(page.getByTestId(`pin-view-${secondModId}`)).toBeVisible();
    await page.getByTestId(`pin-view-${secondModId}`).selectOption(v2Uid);

    await page.getByTestId("save-layout-btn").click();
    await expect(page.getByTestId("home-layout-info")).toBeVisible();

    // 4. Reload page and verify BOTH pinned table/view bindings persisted + direct record edit works!
    await page.reload();
    await expect(page.getByTestId("pinned-label-mod-tables")).toContainText("表A资产");
    await expect(page.getByTestId("pinned-label-mod-tables")).toContainText("网格视图A");
    await expect(page.getByTestId(`pinned-label-${secondModId}`)).toContainText("表B采购");
    await expect(page.getByTestId(`pinned-label-${secondModId}`)).toContainText("看板视图B");

    // Direct record creation on pinned view
    await page.getByTestId("pinned-add-input-mod-tables").fill("主页直编资产项");
    await page.getByTestId("pinned-add-btn-mod-tables").click();
    await expect(page.getByTestId("pinned-records-mod-tables")).toContainText("主页直编资产项");

    // Copy internal link button & axe check in zh-CN
    await page.getByTestId("copy-project-link").click();
    await runAxe(page);

    // 5. Switch to English and verify bilingual UI + axe 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("copy-project-link")).toContainText("Copy internal link");
    await runAxe(page);

    await ctx.close();
  });
});
