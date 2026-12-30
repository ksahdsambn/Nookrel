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

test.describe("T082 Lazy-loaded Online Workbook, Rust/WASM Calc Core, Chunks, Lease & Version Restore", () => {
  test("verifies zero workbook/WASM load on ordinary tables, lazy workbook open + WASM calc + persistence + version restore + bilingual + worker cleanup", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const requestedUrls: string[] = [];
    page.on("request", (req) => {
      requestedUrls.push(req.url());
    });

    // 1. Setup & login
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      const setupRes = await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T082 Team",
          admin_username: "admin82",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
      expect(setupRes.status()).toBe(201);
    }

    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin82", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(loginRes.status()).toBe(200);
    const loginBody = await loginRes.json();
    const csrf = loginBody.csrf_token as string;

    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB Proj ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    expect(projRes.status()).toBe(201);
    const projectUid = (await projRes.json()).project.project_uid as string;

    // 2. Open project Tables tab (ordinary structured data tables view)
    await page.goto(`${BASE}/projects/${projectUid}/tables`, { waitUntil: "networkidle" });
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    // Resource type filter stays hidden until at least one workbook exists
    await expect(page.getByTestId("tables-type-filter")).toHaveCount(0);
    await expect(page.getByTestId("open-create-menu-btn")).toBeVisible();

    // Verify ZERO workbook chunks or .wasm were requested on ordinary tables page!
    const wbRequestsBefore = requestedUrls.filter(
      (u) => u.includes("WorkbookEditor") || u.includes("nookrel_domain.wasm") || u.includes("workbookCalc"),
    );
    expect(wbRequestsBefore, "Ordinary tables page must NOT load workbook or WASM").toEqual([]);

    // 3. Create a workbook from the Tables workspace
    await page.getByTestId("new-workbook-name-input").fill(`Budget ${suf}`);
    await page.getByTestId("create-workbook-btn").click();

    await expect(page.getByTestId("workbook-editor")).toBeVisible();
    await expect(page.getByTestId("wb-wasm-status")).toContainText("v1", { timeout: 15_000 });
    await expect(page.getByTestId("wb-lease-status")).toContainText(/编辑权|Lease Held/);

    // Verify WASM was actually fetched lazily now
    expect(requestedUrls.some((u) => u.includes("nookrel_domain.wasm"))).toBe(true);

    // 4. Enter A1=10, B1=20.5, C1==A1+B1*2 -> verify evaluated value 51
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("10");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("10");

    await page.getByTestId("wb-cell-B1").click();
    await page.getByTestId("wb-formula-input").fill("20.5");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-B1")).toHaveText("20.5");

    await page.getByTestId("wb-cell-C1").click();
    await page.getByTestId("wb-formula-input").fill("=A1+B1*2");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("51");

    // 5. Mutate A1 -> 100 -> C1 becomes 141
    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("100");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("141");

    // 6. Reload page (close & reopen) and verify persistence
    await page.reload({ waitUntil: "networkidle" });
    await expect(
      page.getByTestId("workbook-editor").or(page.getByTestId("filter-type-workbooks")).first(),
    ).toBeVisible();
    if (await page.getByTestId("filter-type-workbooks").isVisible()) {
      await page.getByTestId("filter-type-workbooks").click();
      const wbTab = page.locator('[data-testid^="workbook-tab-"]').first();
      await wbTab.click();
    }
    await expect(page.getByTestId("workbook-editor")).toBeVisible();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("141");

    // 7. Restore version 4 (when A1=10, B1=20.5, C1=51) -> verify C1=51 and remains editable
    await page.getByTestId("wb-versions-btn").click();
    await expect(page.getByTestId("wb-versions-panel")).toBeVisible();
    await page.getByTestId("wb-restore-v-4").click();
    await expect(page.getByTestId("wb-cell-C1")).toHaveText("51");

    // 7b. Verify workbook rename & dynamic row expansion beyond row 16
    await page.getByTestId("wb-rename-btn").click();
    await page.getByTestId("wb-rename-input").fill(`Budget ${suf} Renamed`);
    await page.getByTestId("wb-rename-save-btn").click();
    await expect(page.getByTestId("wb-title")).toHaveText(`Budget ${suf} Renamed`);

    await page.getByTestId("wb-add-rows-btn").click();
    await expect(page.getByTestId("wb-cell-A20")).toBeVisible();

    // Verify fullscreen toggle & axe-core in zh-CN
    await page.getByTestId("wb-fullscreen-btn").click();
    await expect(page.getByTestId("workbook-editor")).toHaveClass(/nk-wb-fullscreen/);
    await runAxe(page);
    await page.getByTestId("wb-fullscreen-btn").click();

    // 8. Switch language to English and verify bilingual UI & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("wb-back-btn")).toHaveText("Back to Tables");
    await runAxe(page);

    // 9. Leave workbook -> verify Web Worker is terminated (active workers === 0)
    await page.getByTestId("wb-back-btn").click();
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    const activeWorkers = await page.evaluate(
      () => (window as unknown as { __nkWorkbookWorkersActive?: number }).__nkWorkbookWorkersActive ?? 0,
    );
    expect(activeWorkers).toBe(0);

    await ctx.close();
  });

  test("soft-deletes workbooks inside WorkbookEditor & via tab context menu with filter-reset guard, worker cleanup, Recycle Bin restore & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      const setupRes = await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T082 Delete Team",
          admin_username: "admin82",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
      expect(setupRes.status()).toBe(201);
    }

    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin82", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(loginRes.status()).toBe(200);
    const csrf = (await loginRes.json()).csrf_token as string;

    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { locale: "zh-CN" },
    });

    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `WB Delete Proj ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    expect(projRes.status()).toBe(201);
    const puid = (await projRes.json()).project.project_uid as string;

    // Setup 1 structured table + 2 workbooks
    const tblRes = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        name: "保留数据表",
        fields: [{ name: "名称", field_type: "text", is_primary: true }],
      },
    });
    expect(tblRes.status()).toBe(201);
    const tblUid = (await tblRes.json()).table.table_uid as string;

    const wb1Res = await page.request.post(`${BASE}/api/v1/projects/${puid}/workbooks`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { name: "WB Alpha" },
    });
    expect(wb1Res.status()).toBe(201);
    const wb1 = (await wb1Res.json()).workbook.workbook_uid as string;

    const wb2Res = await page.request.post(`${BASE}/api/v1/projects/${puid}/workbooks`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { name: "WB Beta" },
    });
    expect(wb2Res.status()).toBe(201);
    const wb2 = (await wb2Res.json()).workbook.workbook_uid as string;

    await page.goto(`${BASE}/projects/${puid}/tables`, { waitUntil: "networkidle" });
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await expect(page.getByTestId(`table-tab-${tblUid}`)).toBeVisible();
    await expect(page.getByTestId(`workbook-tab-${wb1}`)).toBeVisible();
    await expect(page.getByTestId(`workbook-tab-${wb2}`)).toBeVisible();

    // Open WB Alpha and populate A1=42 (wait for persistence & busy=false)
    await page.getByTestId(`workbook-tab-${wb1}`).click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();
    await expect(page.getByTestId("wb-wasm-status")).toContainText("v1", { timeout: 15_000 });
    await expect(page.getByTestId("wb-lease-status")).toContainText(/编辑权|Lease Held/);

    await page.getByTestId("wb-cell-A1").click();
    await page.getByTestId("wb-formula-input").fill("42");
    await page.getByTestId("wb-apply-cell-btn").click();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("42");
    await expect(page.getByTestId("wb-info")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId("wb-apply-cell-btn")).toBeEnabled();

    // 1. Inside WorkbookEditor: open delete modal -> axe check -> Cancel
    await page.getByTestId("wb-more-menu-btn").click();
    await page.getByTestId("wb-delete-workbook-btn").click();
    await expect(page.getByTestId("wb-delete-confirm-modal")).toBeVisible();
    await runAxe(page);
    await page.getByTestId("wb-delete-cancel-btn").click();
    await expect(page.locator('[data-testid="wb-delete-confirm-modal"]')).toHaveCount(0);

    // 2. Confirm delete WB Alpha inside WorkbookEditor -> returns to workspace, toast visible, tab gone, 0 workers
    await page.getByTestId("wb-more-menu-btn").click();
    await page.getByTestId("wb-delete-workbook-btn").click();
    await expect(page.getByTestId("wb-delete-confirm-modal")).toBeVisible();
    await page.getByTestId("wb-delete-confirm-btn").click();
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await expect(page.getByTestId("tables-info")).toBeVisible();
    await expect(page.getByTestId("tables-info")).toContainText("WB Alpha");
    await expect(page.locator(`[data-testid="workbook-tab-${wb1}"]`)).toHaveCount(0);
    await expect
      .poll(async () =>
        page.evaluate(
          () =>
            (window as unknown as { __nkWorkbookWorkersActive?: number })
              .__nkWorkbookWorkersActive ?? 0,
        ),
      )
      .toBe(0);

    // 3. Filter to Workbooks only, delete WB Beta via tab right-click -> verifies resourceTypeFilter auto-reset guard!
    await page.getByTestId("filter-type-workbooks").click();
    await expect(page.locator(`[data-testid="table-tab-${tblUid}"]`)).toHaveCount(0);
    await expect(page.getByTestId(`workbook-tab-${wb2}`)).toBeVisible();

    await page.getByTestId(`workbook-tab-${wb2}`).click({ button: "right" });
    await expect(page.getByTestId("resource-tab-context-menu")).toBeVisible();
    await expect(page.locator('[data-testid="tab-ctx-duplicate-btn"]')).toHaveCount(0);
    await page.getByTestId("tab-ctx-delete-btn").click();
    await expect(page.getByTestId("resource-delete-confirm-modal")).toBeVisible();
    await expect(page.getByTestId("resource-delete-target-name")).toContainText("WB Beta");
    await expect(page.getByTestId("resource-delete-recycle-hint")).toBeVisible();
    await runAxe(page);
    await page.getByTestId("resource-delete-confirm-btn").click();

    await expect(page.locator('[data-testid="resource-delete-confirm-modal"]')).toHaveCount(0);
    await expect(page.getByTestId("tables-info")).toBeVisible();
    await expect(page.getByTestId("tables-info")).toContainText("WB Beta");
    await expect(page.locator(`[data-testid="workbook-tab-${wb2}"]`)).toHaveCount(0);
    await expect(page.locator('[data-testid="tables-type-filter"]')).toHaveCount(0);
    await expect(page.getByTestId(`table-tab-${tblUid}`)).toBeVisible();

    // 4. Verify Recycle Bin API & restore WB Alpha -> A1 still has 42
    const rbRes = await page.request.get(`${BASE}/api/v1/recycle-bin?resource_type=workbook`);
    expect(rbRes.status()).toBe(200);
    const rbJson = (await rbRes.json()) as {
      items: Array<{ resource_type: string; resource_uid: string }>;
    };
    expect(
      rbJson.items.some((item) => item.resource_type === "workbook" && item.resource_uid === wb1),
    ).toBe(true);

    const restoreRes = await page.request.post(
      `${BASE}/api/v1/recycle-bin/workbook/${wb1}/restore`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {},
      },
    );
    expect(restoreRes.status()).toBe(200);

    await page.goto(`${BASE}/projects/${puid}/tables`, { waitUntil: "networkidle" });
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await expect(page.getByTestId(`workbook-tab-${wb1}`)).toBeVisible();
    await page.getByTestId(`workbook-tab-${wb1}`).click();
    await expect(page.getByTestId("workbook-editor")).toBeVisible();
    await expect(page.getByTestId("wb-cell-A1")).toHaveText("42", { timeout: 15_000 });

    await ctx.close();
  });
});
