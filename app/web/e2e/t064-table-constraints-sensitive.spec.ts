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

test.describe("T064 Table constraints, type conversion, field deletion & sensitive columns", () => {
  test("verifies delete preview/cancel/replace, type conversion preserving failed values, sensitive redaction, and 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageViewer = await ctxViewer.newPage();

    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T064 Team",
          admin_username: "admin64",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin64", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    const uResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: "viewer64",
        password: "ViewerPassword123!",
        display_name: "Viewer 64",
      },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = (await uResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: "T064 约束与敏感列项目" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const memResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    // Create table with primary text, code text, salary text, and deletable text column
    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: "员工台账表",
        fields: [
          { name: "标题", field_type: "text", is_primary: true },
          { name: "编号", field_type: "text" },
          { name: "薪资", field_type: "text" },
          { name: "待删列", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const fPrimary = tblJson.table.fields[0].field_uid as string;
    const fCode = tblJson.table.fields[1].field_uid as string;
    const fSalary = tblJson.table.fields[2].field_uid as string;
    const fDel = tblJson.table.fields[3].field_uid as string;

    // Insert 2 records: one numeric string "100", one non-numeric "not-a-num"
    const r1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fPrimary]: "员工甲",
            [fCode]: "100",
            [fDel]: "保留测试值",
          },
        },
      },
    );
    expect(r1Resp.status()).toBe(201);
    const rec1 = (await r1Resp.json()).record.record_uid as string;

    const r2Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fPrimary]: "员工乙",
            [fCode]: "not-a-num",
          },
        },
      },
    );
    expect(r2Resp.status()).toBe(201);
    const rec2 = (await r2Resp.json()).record.record_uid as string;

    // Register a consumer dependency on "待删列"
    const depResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/fields/${fDel}/dependencies`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          consumer_kind: "formula",
          consumer_uid: "fld_summary_formula",
          consumer_name: "汇总公式依赖",
        },
      },
    );
    expect(depResp.status()).toBeLessThan(300);

    // Admin navigates to tables workspace
    await pageAdmin.goto(`${BASE}/projects/${puid}/tables`);
    await expect(pageAdmin.getByTestId("basic-records-table")).toBeVisible();
    await expect(pageAdmin.getByTestId(`primary-field-badge-${fPrimary}`)).toBeVisible();

    // 1. Delete field preview -> Cancel leaves field & data untouched -> Confirm with replacement deletes it
    await pageAdmin.getByTestId(`field-settings-btn-${fDel}`).click();
    await expect(pageAdmin.getByTestId(`field-settings-panel-${fDel}`)).toBeVisible();
    await pageAdmin.getByTestId(`field-delete-btn-${fDel}`).click();
    await expect(pageAdmin.getByTestId("field-delete-preview-panel")).toBeVisible();
    await expect(pageAdmin.getByTestId("field-delete-impact-records")).toContainText("1");
    await expect(pageAdmin.getByTestId("field-delete-impact-deps")).toContainText("1");
    await expect(pageAdmin.getByTestId("field-delete-deps-list")).toContainText("汇总公式依赖");

    // Cancel must not mutate schema or data
    await pageAdmin.getByTestId("field-delete-cancel-btn").click();
    await expect(pageAdmin.getByTestId("field-delete-preview-panel")).toBeHidden();
    await expect(pageAdmin.getByTestId(`field-row-${fDel}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`cell-${rec1}-${fDel}`)).toHaveText("保留测试值");

    // Re-open delete preview, select replacement field, and confirm delete
    await pageAdmin.getByTestId(`field-delete-btn-${fDel}`).click();
    await expect(pageAdmin.getByTestId("field-delete-preview-panel")).toBeVisible();
    await pageAdmin.getByTestId("field-delete-replacement-select").selectOption(fPrimary);
    await pageAdmin.getByTestId("field-delete-confirm-btn").click();
    await expect(pageAdmin.getByTestId(`field-row-${fDel}`)).toBeHidden();

    // 2. Type conversion preview & confirm on "编号" ("100" ok, "not-a-num" failed & preserved)
    await pageAdmin.getByTestId(`field-settings-btn-${fCode}`).click();
    await expect(pageAdmin.getByTestId(`field-settings-panel-${fCode}`)).toBeVisible();
    await pageAdmin.getByTestId(`field-convert-type-${fCode}`).selectOption("integer");
    await pageAdmin.getByTestId(`field-convert-preview-btn-${fCode}`).click();
    const summaryEl = pageAdmin.getByTestId("field-convert-preview-summary");
    await expect(summaryEl).toBeVisible();
    await expect(summaryEl).toContainText("1");
    await expect(summaryEl).toContainText(/失败 1|Failed 1/);

    await pageAdmin.getByTestId(`field-convert-confirm-btn-${fCode}`).click();
    await expect(pageAdmin.getByTestId("tables-info")).toBeVisible();
    await expect(pageAdmin.getByTestId(`cell-${rec1}-${fCode}`)).toHaveText("100");
    await expect(pageAdmin.getByTestId(`cell-${rec2}-${fCode}`)).toHaveText("not-a-num");

    // 3. Enable admin-only sensitive policy on "薪资" & enter secret value
    const SECRET_SALARY = "TOP-SECRET-SALARY-88888";
    await pageAdmin.getByTestId(`field-settings-btn-${fSalary}`).click();
    await expect(pageAdmin.getByTestId(`field-settings-panel-${fSalary}`)).toBeVisible();
    await pageAdmin.getByTestId(`field-sensitive-toggle-${fSalary}`).check();
    await pageAdmin.getByTestId(`field-save-settings-btn-${fSalary}`).click();
    await expect(pageAdmin.getByTestId(`sensitive-field-badge-${fSalary}`)).toBeVisible();

    // Admin writes secret value into rec1
    await pageAdmin.getByTestId(`edit-record-btn-${rec1}`).click();
    await expect(pageAdmin.getByTestId("record-editor-form")).toBeVisible();
    await pageAdmin.getByTestId(`record-input-${fSalary}`).fill(SECRET_SALARY);
    await pageAdmin.getByTestId("save-record-btn").click();
    await expect(pageAdmin.getByTestId(`cell-${rec1}-${fSalary}`)).toHaveText(SECRET_SALARY);

    // 4. Viewer opens table in second browser context -> redacted badge shown & ZERO raw secret in DOM/HTML/API
    const lrView = await pageViewer.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "viewer64", password: "ViewerPassword123!" },
      headers: { origin },
    });
    expect(lrView.status()).toBe(200);

    await pageViewer.goto(`${BASE}/projects/${puid}/tables`);
    await expect(pageViewer.getByTestId("basic-records-table")).toBeVisible();
    await expect(pageViewer.getByTestId(`sensitive-field-badge-${fSalary}`)).toBeVisible();
    await expect(
      pageViewer.getByTestId(`sensitive-redacted-cell-${rec1}-${fSalary}`),
    ).toBeVisible();

    const viewerText = await pageViewer.locator("body").innerText();
    const viewerHtml = await pageViewer.content();
    expect(viewerText).not.toContain(SECRET_SALARY);
    expect(viewerHtml).not.toContain(SECRET_SALARY);

    // Verify API JSON response for viewer also contains zero raw secret
    const viewerApiResp = await pageViewer.request.get(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
    );
    expect(viewerApiResp.status()).toBe(200);
    const viewerApiRaw = await viewerApiResp.text();
    expect(viewerApiRaw).not.toContain(SECRET_SALARY);

    // 5. Run axe-core on both admin and viewer pages (0 violations)
    await runAxe(pageAdmin);
    await runAxe(pageViewer);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
