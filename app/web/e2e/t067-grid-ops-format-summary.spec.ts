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

interface TableFieldResp {
  field_uid: string;
  name: string;
  field_type: string;
  position: number;
}

interface RecordResp {
  record_uid: string;
  version: number;
  position: number;
  values: Record<string, unknown>;
}

async function fetchTableFields(
  page: import("@playwright/test").Page,
  puid: string,
  tuid: string,
): Promise<TableFieldResp[]> {
  const resp = await page.request.get(`${BASE}/api/v1/projects/${puid}/tables/${tuid}`);
  expect(resp.status()).toBe(200);
  const data = (await resp.json()) as { table: { fields: TableFieldResp[] } };
  return data.table.fields;
}

async function fetchRecordsList(
  page: import("@playwright/test").Page,
  puid: string,
  tuid: string,
): Promise<RecordResp[]> {
  const resp = await page.request.get(
    `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records?limit=50`,
  );
  expect(resp.status()).toBe(200);
  const data = (await resp.json()) as { records: RecordResp[] };
  return data.records;
}

test.describe("T067 Grid Row/Col Ops, Freeze/Resize/Wrap, Show/Hide, Hidden-Row Paste, Conditional Formatting & Summary Footer", () => {
  test("verifies row/col CRUD & drag-reorder persistence, freeze/resize/height/wrap persistence, hidden-col authz notice & sensitive masking, T066xT067 hidden-row paste guard, stable conditional formatting, multi-currency summary footer, bilingual switch & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctxAdmin.newPage();
    const pageViewer = await ctxViewer.newPage();

    // 1. Setup & login admin
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T067 Team",
          admin_username: "admin67",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin67", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    // Ensure zh-CN locale at start
    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { locale: "zh-CN" },
    });

    // Create viewer user for sensitive-column authorization verification
    const viewerUsername = `viewer67_${Date.now()}`;
    const uResp = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        username: viewerUsername,
        password: "ViewerPassword123!",
        display_name: "Viewer 67",
      },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = (await uResp.json()).user_uid as string;

    // Create project & add viewer
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { name: "T067 网格高级操作与汇总项目" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const memResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    // Seed table with primary text, integer amount, currency budget, note, sensitive salary, plus extra columns for horizontal scroll
    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        name: "T067 运营台账表",
        fields: [
          { name: "标题", field_type: "text", is_primary: true },
          { name: "数量", field_type: "integer" },
          { name: "预算", field_type: "currency", config: { default_currency: "CNY", scale: 2 } },
          { name: "备注", field_type: "text" },
          { name: "薪资", field_type: "text" },
          { name: "扩展列A", field_type: "text" },
          { name: "扩展列B", field_type: "text" },
          { name: "扩展列C", field_type: "text" },
          { name: "扩展列D", field_type: "text" },
          { name: "扩展列E", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    let schemaVer = tblJson.table.schema_version as number;
    const initFields = tblJson.table.fields as TableFieldResp[];
    expect(initFields.length).toBe(10);

    const fTitle = initFields[0]!.field_uid;
    const fQty = initFields[1]!.field_uid;
    const fBudget = initFields[2]!.field_uid;
    const fNote = initFields[3]!.field_uid;
    const fSecret = initFields[4]!.field_uid;

    // Enable admin-only sensitive policy on fSecret
    const sensResp = await page.request.patch(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/fields/${fSecret}`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          expected_schema_version: schemaVer,
          config: {
            sensitive_policy: {
              enabled: true,
              classification: "confidential",
              allow_view_roles: ["team_owner", "team_admin", "project_admin"],
              allow_edit_roles: ["team_owner", "team_admin", "project_admin"],
              allow_export_roles: ["team_owner", "team_admin", "project_admin"],
              allow_outbound: false,
              allow_model: false,
              allow_agent: false,
            },
          },
        },
      },
    );
    expect(sensResp.status()).toBe(200);
    schemaVer = (await sensResp.json()).table?.schema_version ?? schemaVer + 1;

    const SECRET_SALARY = "TOP-SECRET-T067-888999";

    // Seed 4 rows (quantities: 10, 20, 150, 40; currencies: CNY 100, CNY 200, USD 50, USD 70)
    const batchResp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/batch`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          expected_schema_version: schemaVer,
          items: [
            {
              op: "create",
              values: {
                [fTitle]: "Alpha",
                [fQty]: 10,
                [fBudget]: { amount: "100", currency: "CNY" },
                [fNote]: "row-1",
                [fSecret]: SECRET_SALARY,
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "Beta",
                [fQty]: 20,
                [fBudget]: { amount: "200", currency: "CNY" },
                [fNote]: "row-2",
                [fSecret]: "CONFIDENTIAL-B",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "Gamma",
                [fQty]: 150,
                [fBudget]: { amount: "50", currency: "USD" },
                [fNote]: "row-3",
                [fSecret]: "CONFIDENTIAL-C",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "Delta",
                [fQty]: 40,
                [fBudget]: { amount: "70", currency: "USD" },
                [fNote]: "row-4",
                [fSecret]: "CONFIDENTIAL-D",
              },
            },
          ],
        },
      },
    );
    expect(batchResp.status()).toBe(200);
    const created = (await batchResp.json()).batch.created as RecordResp[];
    expect(created.length).toBe(4);
    const [r0, r1, r2, r3] = created.map((r) => r.record_uid) as [string, string, string, string];

    const cell = (recUid: string, fieldUid: string) =>
      page.getByTestId(`grid-cell-${recUid}-${fieldUid}`);

    const waitLayoutPut = () =>
      page.waitForResponse(
        (res) =>
          res.url().includes("/grid-layout") &&
          res.request().method() === "PUT" &&
          res.status() === 200,
      );

    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(cell(r0, fTitle)).toHaveText("Alpha");
    await expect(cell(r2, fQty)).toHaveText("150");
    await expect(cell(r0, fSecret)).toHaveText(SECRET_SALARY);

    // =========================================================================
    // Scenario 1: Row add / duplicate / delete / drag-reorder
    //             & Column add / rename / duplicate / delete / drag-reorder
    //             -> reload page -> verify names & order persisted
    // =========================================================================
    // Add row
    const addRowRespPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-add-row-btn").click();
    const addRowResp = await addRowRespPromise;
    expect(addRowResp.status()).toBe(200);
    const addedRowUid = ((await addRowResp.json()).batch.created[0] as RecordResp).record_uid;
    await expect(page.getByTestId("virtual-table-grid")).toHaveAttribute("data-total-rows", "5");

    // Duplicate selected row r0
    await page.getByTestId(`grid-row-header-${r0}`).click();
    const dupRowRespPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-duplicate-rows-btn").click();
    const dupRowResp = await dupRowRespPromise;
    expect(dupRowResp.status()).toBe(200);
    const dupRowUid = ((await dupRowResp.json()).batch.created[0] as RecordResp).record_uid;
    await expect(page.getByTestId("virtual-table-grid")).toHaveAttribute("data-total-rows", "6");
    await expect(cell(dupRowUid, fTitle)).toHaveText("Alpha");

    // Delete both extra rows (addedRowUid & dupRowUid)
    await page.getByTestId(`grid-row-header-${addedRowUid}`).click();
    await page.getByTestId(`grid-row-header-${dupRowUid}`).click({ modifiers: ["Control"] });
    const delRowsRespPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-delete-rows-btn").click();
    expect((await delRowsRespPromise).status()).toBe(200);
    await expect(page.getByTestId("virtual-table-grid")).toHaveAttribute("data-total-rows", "4");

    // Row drag-reorder: drag r3 onto r2 -> expected order [r0, r1, r3, r2]
    const reorderRowsPromise = page.waitForResponse(
      (res) => res.url().includes("/records/reorder") && res.request().method() === "POST",
    );
    await page.getByTestId(`grid-row-header-${r3}`).dragTo(page.getByTestId(`grid-row-header-${r2}`));
    expect((await reorderRowsPromise).status()).toBe(200);

    // Column add, rename, duplicate, delete via Columns menu
    await page.getByTestId("grid-columns-menu-btn").click();
    await expect(page.getByTestId("grid-columns-panel")).toBeVisible();

    // Add column "临时列"
    const addColPromise = page.waitForResponse(
      (res) =>
        res.url().includes(`/tables/${tuid}/fields`) &&
        res.request().method() === "POST" &&
        !res.url().includes("/reorder"),
    );
    await page.getByTestId("grid-add-col-name").fill("临时列");
    await page.getByTestId("grid-add-col-submit").click();
    expect([200, 201]).toContain((await addColPromise).status());
    const fieldsAfterAdd = await fetchTableFields(page, puid, tuid);
    const tempField = fieldsAfterAdd.find((f) => f.name === "临时列");
    expect(tempField).toBeDefined();
    const fTemp = tempField!.field_uid;
    await expect(page.getByTestId(`grid-col-manage-${fTemp}`)).toBeVisible();

    // Rename "临时列" -> "重命名列"
    await page.getByTestId(`grid-col-rename-btn-${fTemp}`).click();
    await page.getByTestId(`grid-col-rename-input-${fTemp}`).fill("重命名列");
    const renameColPromise = page.waitForResponse(
      (res) => res.url().includes(`/fields/${fTemp}`) && res.request().method() === "PATCH",
    );
    await page.getByTestId(`grid-col-rename-save-${fTemp}`).click();
    expect((await renameColPromise).status()).toBe(200);
    await expect(page.getByTestId(`grid-col-manage-${fTemp}`)).toContainText("重命名列");

    // Duplicate "重命名列"
    const dupColPromise = page.waitForResponse(
      (res) =>
        res.url().includes(`/tables/${tuid}/fields`) &&
        res.request().method() === "POST" &&
        !res.url().includes("/reorder"),
    );
    await page.getByTestId(`grid-col-dup-btn-${fTemp}`).click();
    expect([200, 201]).toContain((await dupColPromise).status());
    const fieldsAfterDup = await fetchTableFields(page, puid, tuid);
    const dupField = fieldsAfterDup.find((f) => f.name.includes("重命名列") && f.field_uid !== fTemp);
    expect(dupField).toBeDefined();
    const fDup = dupField!.field_uid;
    await expect(page.getByTestId(`grid-col-manage-${fDup}`)).toBeVisible();

    // Delete duplicated column via grid delete -> delegates to T064 preview/confirmation
    await page.getByTestId(`grid-col-del-btn-${fDup}`).click();
    await expect(page.getByTestId("field-delete-preview-panel")).toBeVisible();
    const delColPromise = page.waitForResponse(
      (res) => res.url().includes(`/fields/${fDup}`) && res.request().method() === "DELETE",
    );
    await page.getByTestId("field-delete-confirm-btn").click();
    expect([200, 204]).toContain((await delColPromise).status());
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId(`field-row-${fDup}`)).toHaveCount(0);
    if (await page.getByTestId("grid-columns-panel").isVisible()) {
      await page.getByTestId("grid-columns-menu-btn").click();
      await expect(page.getByTestId("grid-columns-panel")).toHaveCount(0);
    }

    // Column drag-reorder: drag fNote onto fBudget
    const reorderColsPromise = page.waitForResponse(
      (res) => res.url().includes("/fields/reorder") && res.request().method() === "POST",
    );
    await page
      .getByTestId(`grid-col-header-${fNote}`)
      .dragTo(page.getByTestId(`grid-col-header-${fBudget}`));
    expect((await reorderColsPromise).status()).toBe(200);

    // Reload page -> verify renamed column, column order, and row order all persisted
    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();

    const persistedFields = await fetchTableFields(page, puid, tuid);
    expect(persistedFields.find((f) => f.field_uid === fTemp)?.name).toBe("重命名列");
    expect(persistedFields.find((f) => f.field_uid === fDup)).toBeUndefined();
    const noteIdx = persistedFields.findIndex((f) => f.field_uid === fNote);
    const budgetIdx = persistedFields.findIndex((f) => f.field_uid === fBudget);
    expect(noteIdx).toBeGreaterThanOrEqual(0);
    expect(budgetIdx).toBeGreaterThanOrEqual(0);
    expect(noteIdx).toBeLessThan(budgetIdx);

    const persistedRecords = await fetchRecordsList(page, puid, tuid);
    expect(persistedRecords.map((r) => r.record_uid)).toEqual([r0, r1, r3, r2]);

    // =========================================================================
    // Scenario 2: Freeze 2 columns, resize column width, switch row height to tall,
    //             toggle Wrap -> reload -> verify freeze, width, row height, wrap persisted
    // =========================================================================
    await page.getByTestId("grid-freeze-select").selectOption("2");

    // Resize fTitle column by +80px
    const titleHeader = page.getByTestId(`grid-col-header-${fTitle}`);
    const titleResizer = page.getByTestId(`grid-col-resizer-${fTitle}`);
    await titleHeader.scrollIntoViewIfNeeded();
    await titleResizer.scrollIntoViewIfNeeded();
    const titleBoxBefore = await titleHeader.boundingBox();
    expect(titleBoxBefore).not.toBeNull();
    const resizerBox = await titleResizer.boundingBox();
    expect(resizerBox).not.toBeNull();

    await page.mouse.move(resizerBox!.x + resizerBox!.width / 2, resizerBox!.y + resizerBox!.height / 2);
    await page.mouse.down();
    await page.mouse.move(
      resizerBox!.x + resizerBox!.width / 2 + 80,
      resizerBox!.y + resizerBox!.height / 2,
      { steps: 6 },
    );
    await page.mouse.up();

    const titleBoxResized = await titleHeader.boundingBox();
    expect(titleBoxResized).not.toBeNull();
    expect(titleBoxResized!.width).toBeGreaterThanOrEqual(titleBoxBefore!.width + 60);

    // Switch row height to tall (64) & enable Wrap -> wait for PUT /grid-layout
    await page.getByTestId("grid-row-height-select").selectOption("64");
    const layoutSave2 = waitLayoutPut();
    await page.getByTestId("grid-wrap-toggle-btn").click();
    await layoutSave2;
    await expect(page.getByTestId("grid-wrap-toggle-btn")).toHaveAttribute("aria-pressed", "true");

    // Verify first 2 frozen columns remain sticky when scrolling horizontally
    const qtyHeader = page.getByTestId(`grid-col-header-${fQty}`);
    const titleXBeforeScroll = (await titleHeader.boundingBox())!.x;
    const qtyXBeforeScroll = (await qtyHeader.boundingBox())!.x;
    await page.getByTestId("grid-viewport").evaluate((el) => {
      el.scrollLeft = 420;
    });
    await expect(titleHeader).toBeVisible();
    await expect(qtyHeader).toBeVisible();
    const titleXAfterScroll = (await titleHeader.boundingBox())!.x;
    const qtyXAfterScroll = (await qtyHeader.boundingBox())!.x;
    expect(Math.abs(titleXAfterScroll - titleXBeforeScroll)).toBeLessThan(4);
    expect(Math.abs(qtyXAfterScroll - qtyXBeforeScroll)).toBeLessThan(4);

    // Reload and verify freeze, width, row height, wrap persisted
    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId("grid-freeze-select")).toHaveValue("2");
    await expect(page.getByTestId("grid-row-height-select")).toHaveValue("64");
    await expect(page.getByTestId("grid-wrap-toggle-btn")).toHaveAttribute("aria-pressed", "true");
    const titleBoxAfterReload = await page.getByTestId(`grid-col-header-${fTitle}`).boundingBox();
    expect(titleBoxAfterReload).not.toBeNull();
    expect(titleBoxAfterReload!.width).toBeGreaterThanOrEqual(titleBoxBefore!.width + 60);
    const rowBoxAfterReload = await page.getByTestId(`grid-row-${r0}`).boundingBox();
    expect(rowBoxAfterReload).not.toBeNull();
    expect(rowBoxAfterReload!.height).toBeGreaterThanOrEqual(63);

    // =========================================================================
    // Scenario 3: Hide column (grid-hidden-col-auth-notice visible) +
    //             verify backend-restricted sensitive column stays masked for unauthorized viewer
    // =========================================================================
    await page.getByTestId("grid-columns-menu-btn").click();
    await expect(page.getByTestId("grid-columns-panel")).toBeVisible();
    await expect(page.getByTestId("grid-hidden-col-auth-notice")).toBeVisible();
    await expect(page.getByTestId("grid-hidden-col-auth-notice")).toContainText("隐藏列");

    // Accessibility check with Columns panel open (zh-CN)
    await runAxe(page);

    // Hide fNote in admin UI
    const hideColSave = waitLayoutPut();
    await page.getByTestId(`grid-col-toggle-${fNote}`).click();
    await hideColSave;
    await expect(page.getByTestId(`grid-col-header-${fNote}`)).toHaveCount(0);

    // Unauthorized viewer opens the same table -> sensitive column MUST be masked regardless of UI hide state
    const lrViewer = await pageViewer.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: viewerUsername, password: "ViewerPassword123!" },
      headers: { origin },
    });
    expect(lrViewer.status()).toBe(200);

    await pageViewer.goto(`${BASE}/projects/${puid}/tables`);
    await expect(pageViewer.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageViewer.getByTestId(`grid-cell-${r0}-${fSecret}`)).toHaveText("受限内容");

    const viewerBodyText = await pageViewer.locator("body").innerText();
    const viewerHtml = await pageViewer.content();
    expect(viewerBodyText).not.toContain(SECRET_SALARY);
    expect(viewerHtml).not.toContain(SECRET_SALARY);

    // Verify viewer API response also omits/masks secret regardless of UI hide state
    const viewerRecordsResp = await pageViewer.request.get(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
    );
    expect(viewerRecordsResp.status()).toBe(200);
    expect(await viewerRecordsResp.text()).not.toContain(SECRET_SALARY);

    // Viewer toggles column hide/show on fSecret in their UI -> still masked
    await pageViewer.getByTestId("grid-columns-menu-btn").click();
    await expect(pageViewer.getByTestId("grid-hidden-col-auth-notice")).toBeVisible();
    await pageViewer.getByTestId(`grid-col-toggle-${fSecret}`).click();
    await expect(pageViewer.getByTestId(`grid-col-header-${fSecret}`)).toHaveCount(0);
    await pageViewer.getByTestId(`grid-col-toggle-${fSecret}`).click();
    await expect(pageViewer.getByTestId(`grid-cell-${r0}-${fSecret}`)).toHaveText("受限内容");
    expect(await pageViewer.locator("body").innerText()).not.toContain(SECRET_SALARY);
    await pageViewer.getByTestId("grid-columns-menu-btn").click();
    await runAxe(pageViewer);

    // Admin un-hides fNote and closes Columns menu
    const showColSave = waitLayoutPut();
    await page.getByTestId(`grid-col-toggle-${fNote}`).click();
    await showColSave;
    await expect(page.getByTestId(`grid-col-header-${fNote}`)).toBeVisible();
    await page.getByTestId("grid-columns-menu-btn").click();

    // =========================================================================
    // Scenario 4: T066xT067 Hidden-row paste verification
    //             Row order is [r0, r1, r3, r2] -> hide row 2 (r1)
    // =========================================================================
    await expect(cell(r0, fNote)).toHaveText("row-1");
    await expect(cell(r1, fNote)).toHaveText("row-2");
    await expect(cell(r3, fNote)).toHaveText("row-4");

    // Hide row 2 (r1)
    await page.getByTestId(`grid-row-header-${r1}`).click();
    const hideRowSave1 = waitLayoutPut();
    await page.getByTestId("grid-hide-rows-btn").click();
    await hideRowSave1;
    await expect(page.getByTestId(`grid-row-${r1}`)).toHaveCount(0);
    await expect(page.getByTestId("grid-unhide-rows-btn")).toContainText("1");

    // Paste 2 rows starting at row 1 (r0, fNote) with default UNCHECKED -> skips hidden row 2 (r1), writes r0 & r3
    await cell(r0, fNote).click();
    await page.getByTestId("grid-paste-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toBeVisible();
    await page.getByTestId("grid-paste-textarea").fill("paste-skip-1\npaste-skip-3");

    await expect(page.getByTestId("grid-paste-hidden-warning")).toBeVisible();
    await expect(page.getByTestId("grid-paste-hidden-warning")).toContainText("1");
    await expect(page.getByTestId("grid-paste-include-hidden-checkbox")).not.toBeChecked();

    const pasteSkipPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-paste-commit-btn").click();
    expect((await pasteSkipPromise).status()).toBe(200);
    await expect(page.getByTestId("grid-paste-modal")).toHaveCount(0);

    // Unhide rows -> verify hidden row 2 (r1) UNCHANGED and row 3 (r3) updated
    const unhideRowSave1 = waitLayoutPut();
    await page.getByTestId("grid-unhide-rows-btn").click();
    await unhideRowSave1;
    await expect(cell(r0, fNote)).toHaveText("paste-skip-1");
    await expect(cell(r1, fNote)).toHaveText("row-2");
    await expect(cell(r3, fNote)).toHaveText("paste-skip-3");

    // Hide row 2 (r1) again, paste 2 rows with grid-paste-include-hidden-checkbox CHECKED -> updates r0 & hidden r1
    await page.getByTestId(`grid-row-header-${r1}`).click();
    const hideRowSave2 = waitLayoutPut();
    await page.getByTestId("grid-hide-rows-btn").click();
    await hideRowSave2;

    await cell(r0, fNote).click();
    await page.getByTestId("grid-paste-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toBeVisible();
    await page.getByTestId("grid-paste-textarea").fill("paste-inc-1\npaste-inc-hidden-2");

    await expect(page.getByTestId("grid-paste-hidden-warning")).toBeVisible();
    await expect(page.getByTestId("grid-paste-hidden-warning")).toContainText("1");
    await page.getByTestId("grid-paste-include-hidden-checkbox").check();
    await expect(page.getByTestId("grid-paste-include-hidden-checkbox")).toBeChecked();

    const pasteIncPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-paste-commit-btn").click();
    expect((await pasteIncPromise).status()).toBe(200);
    await expect(page.getByTestId("grid-paste-modal")).toHaveCount(0);

    // Unhide rows -> verify hidden row 2 (r1) WAS updated, r3 untouched
    const unhideRowSave2 = waitLayoutPut();
    await page.getByTestId("grid-unhide-rows-btn").click();
    await unhideRowSave2;
    await expect(cell(r0, fNote)).toHaveText("paste-inc-1");
    await expect(cell(r1, fNote)).toHaveText("paste-inc-hidden-2");
    await expect(cell(r3, fNote)).toHaveText("paste-skip-3");

    // =========================================================================
    // Scenario 5: Conditional formatting (数量 > 100 -> danger)
    //             survives column rename, column drag-reorder, and full page reload
    // =========================================================================
    await page.getByTestId("grid-cond-format-btn").click();
    await expect(page.getByTestId("grid-cond-panel")).toBeVisible();
    await page.getByTestId("grid-cond-field-select").selectOption(fQty);
    await page.getByTestId("grid-cond-op-select").selectOption("gt");
    await page.getByTestId("grid-cond-value-input").fill("100");
    await page.getByTestId("grid-cond-tone-select").selectOption("danger");

    const cfSavePromise = waitLayoutPut();
    await page.getByTestId("grid-cond-add-btn").click();
    await cfSavePromise;

    // Accessibility check with Conditional Formatting panel open (zh-CN)
    await runAxe(page);

    // Verify exact cell match (r2 has 150 -> danger; r0=10, r1=20, r3=40 -> empty tone)
    await expect(cell(r2, fQty)).toHaveAttribute("data-cf-tone", "danger");
    await expect(cell(r0, fQty)).toHaveAttribute("data-cf-tone", "");
    await expect(cell(r1, fQty)).toHaveAttribute("data-cf-tone", "");
    await expect(cell(r3, fQty)).toHaveAttribute("data-cf-tone", "");

    // Close cond panel, rename fQty -> "实际数量", drag-reorder fQty onto fBudget, reload
    await page.getByTestId("grid-cond-format-btn").click();
    await page.getByTestId("grid-columns-menu-btn").click();
    await page.getByTestId(`grid-col-rename-btn-${fQty}`).click();
    await page.getByTestId(`grid-col-rename-input-${fQty}`).fill("实际数量");
    const renameQtyPromise = page.waitForResponse(
      (res) => res.url().includes(`/fields/${fQty}`) && res.request().method() === "PATCH",
    );
    await page.getByTestId(`grid-col-rename-save-${fQty}`).click();
    expect((await renameQtyPromise).status()).toBe(200);
    await expect(page.getByTestId(`grid-col-header-${fQty}`)).toContainText("实际数量");
    await page.getByTestId("grid-columns-menu-btn").click();

    const reorderQtyPromise = page.waitForResponse(
      (res) => res.url().includes("/fields/reorder") && res.request().method() === "POST",
    );
    await page
      .getByTestId(`grid-col-header-${fQty}`)
      .dragTo(page.getByTestId(`grid-col-header-${fBudget}`));
    expect((await reorderQtyPromise).status()).toBe(200);

    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId(`grid-col-header-${fQty}`)).toContainText("实际数量");
    await expect(cell(r2, fQty)).toHaveAttribute("data-cf-tone", "danger");
    await expect(cell(r0, fQty)).toHaveAttribute("data-cf-tone", "");
    await expect(cell(r1, fQty)).toHaveAttribute("data-cf-tone", "");
    await expect(cell(r3, fQty)).toHaveAttribute("data-cf-tone", "");

    // =========================================================================
    // Scenario 6: Summary footer — integer count/non_empty/sum/avg/min/max
    //             AND multi-currency grouped sum (CNY 300 | USD 120, NEVER 420)
    // =========================================================================
    const qtyMode = page.getByTestId(`grid-summary-mode-${fQty}`);
    const qtyVal = page.getByTestId(`grid-summary-val-${fQty}`);

    await qtyMode.selectOption("count");
    await expect(qtyVal).toHaveText("4");
    await qtyMode.selectOption("non_empty");
    await expect(qtyVal).toHaveText("4");
    await qtyMode.selectOption("sum");
    await expect(qtyVal).toHaveText("220");
    await qtyMode.selectOption("avg");
    await expect(qtyVal).toHaveText("55");
    await qtyMode.selectOption("min");
    await expect(qtyVal).toHaveText("10");
    await qtyMode.selectOption("max");
    await expect(qtyVal).toHaveText("150");

    // Multi-currency summary on fBudget (CNY 100 + CNY 200 = CNY 300; USD 50 + USD 70 = USD 120)
    const budgetMode = page.getByTestId(`grid-summary-mode-${fBudget}`);
    const budgetVal = page.getByTestId(`grid-summary-val-${fBudget}`);
    const summarySavePromise = waitLayoutPut();
    await budgetMode.selectOption("sum");
    await summarySavePromise;

    await expect(budgetVal).toContainText("CNY 300");
    await expect(budgetVal).toContainText("USD 120");
    expect((await budgetVal.innerText()).trim()).not.toContain("420");

    // Reload and confirm summary footer settings & grouped currency values persist
    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId(`grid-summary-val-${fQty}`)).toHaveText("150");
    const budgetValReloaded = (
      await page.getByTestId(`grid-summary-val-${fBudget}`).innerText()
    ).trim();
    expect(budgetValReloaded).toContain("CNY 300");
    expect(budgetValReloaded).toContain("USD 120");
    expect(budgetValReloaded).not.toContain("420");

    // =========================================================================
    // Scenario 7: Bilingual switch (zh-CN <-> en) & axe-core 0 violations
    // =========================================================================
    await expect(page.getByTestId("grid-columns-menu-btn")).toHaveText("列管理");
    await expect(page.getByTestId("grid-cond-format-btn")).toHaveText("条件着色");
    await expect(page.getByTestId("grid-wrap-toggle-btn")).toHaveText("自动换行：开");

    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();

    await expect(page.getByTestId("grid-columns-menu-btn")).toHaveText("Columns");
    await expect(page.getByTestId("grid-cond-format-btn")).toHaveText("Conditional Color");
    await expect(page.getByTestId("grid-wrap-toggle-btn")).toHaveText("Wrap: On");

    // Open Columns menu in English & run axe-core
    await page.getByTestId("grid-columns-menu-btn").click();
    await expect(page.getByTestId("grid-hidden-col-auth-notice")).toContainText("Hiding a column");
    await runAxe(page);
    await page.getByTestId("grid-columns-menu-btn").click();

    // Open Conditional Formatting panel in English & run axe-core
    await page.getByTestId("grid-cond-format-btn").click();
    await expect(page.getByTestId("grid-cond-panel")).toBeVisible();
    await runAxe(page);
    await page.getByTestId("grid-cond-format-btn").click();

    // Switch back to zh-CN
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "简体中文" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("grid-columns-menu-btn")).toHaveText("列管理");

    await runAxe(page);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
