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
  const severe = results.violations.filter(
    (v: { impact?: string }) => v.impact === "critical" || v.impact === "serious",
  );
  expect(severe, JSON.stringify(severe)).toEqual([]);
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

async function switchLocale(page: import("@playwright/test").Page, target: "zh-CN" | "en") {
  await page.getByTestId("tool-avatar").click();
  await page.getByRole("button", { name: target === "en" ? "English" : "简体中文" }).click();
  await page.getByTestId("tool-avatar").click();
  await expect(page.locator("html")).toHaveAttribute("lang", target);
}

interface ApiFieldDef {
  field_uid: string;
  name: string;
  field_type: string;
}

test.describe("T077 Formula Editor Modal (Catalog, Fullscreen, Bilingual Draft Preservation, Syntax Line:Col, Rename Persistence, Cycle Detection & Axe)", () => {
  test("verifies formula catalog, fullscreen & in-place return, bilingual switch preserving unsaved draft, syntax line:col error, rename reference persistence, cycle path blocking, and axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await ctx.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin, Project, Table (price, qty, total formula, grand formula) & 1 Record
    // -------------------------------------------------------------------------
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T077 Team",
          admin_username: "admin77",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin77", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { locale: "zh-CN" },
    });

    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { name: `T077 Formula-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const projectUid = (await projResp.json()).project.project_uid as string;

    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        name: "Invoices",
        fields: [
          { name: "item", field_type: "text", is_primary: true },
          {
            name: "price",
            field_type: "decimal",
            config: { scale: 2, rounding: "half_up" },
          },
          { name: "qty", field_type: "integer" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tableUid = tblJson.table.table_uid as string;
    let schemaVer = tblJson.table.schema_version as number;
    const initFields = tblJson.table.fields as ApiFieldDef[];
    const fItem = initFields.find((f) => f.name === "item")!.field_uid;
    const fPrice = initFields.find((f) => f.name === "price")!.field_uid;
    const fQty = initFields.find((f) => f.name === "qty")!.field_uid;

    // Add formula fields `total` and `grand`
    const fTotalResp = await page.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          name: "total",
          field_type: "formula",
          expected_schema_version: schemaVer,
        },
      },
    );
    expect(fTotalResp.status()).toBeLessThan(300);
    const fTotalJson = await fTotalResp.json();
    const fTotal = (fTotalJson.field?.field_uid ??
      (fTotalJson.table?.fields as ApiFieldDef[] | undefined)?.find((f) => f.name === "total")
        ?.field_uid) as string;
    expect(fTotal).toBeTruthy();

    const schema1Resp = await page.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}`,
    );
    expect(schema1Resp.status()).toBe(200);
    schemaVer = (await schema1Resp.json()).table.schema_version as number;

    const fGrandResp = await page.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          name: "grand",
          field_type: "formula",
          expected_schema_version: schemaVer,
        },
      },
    );
    expect(fGrandResp.status()).toBeLessThan(300);
    const fGrandJson = await fGrandResp.json();
    const fGrand = (fGrandJson.field?.field_uid ??
      (fGrandJson.table?.fields as ApiFieldDef[] | undefined)?.find((f) => f.name === "grand")
        ?.field_uid) as string;
    expect(fGrand).toBeTruthy();

    // Seed 1 record: price = 12.50, qty = 4
    const recResp = await page.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          values: {
            [fItem]: "Order #1",
            [fPrice]: "12.50",
            [fQty]: 4,
          },
        },
      },
    );
    expect(recResp.status()).toBe(201);

    // Open TablesWorkspace
    await page.goto(`${BASE}/projects/${projectUid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await expect(page.getByTestId("active-table-name")).toHaveText("Invoices");

    // -------------------------------------------------------------------------
    // Test 1: Catalog, Fullscreen & In-Place Return, Bilingual Switch Preserving Unsaved Draft
    // -------------------------------------------------------------------------
    await page.getByTestId(`field-edit-formula-${fTotal}`).click();
    const modal = page.getByTestId("formula-editor-modal");
    await expect(modal).toBeVisible();
    await expect(modal).toHaveAttribute("data-fullscreen", "false");

    // Verify bilingual function catalog renders Chinese summaries in zh-CN
    const catalogList = page.getByTestId("formula-catalog-list");
    await expect(catalogList).toBeVisible();
    await expect(catalogList.locator("li").first()).toBeVisible();
    const zhCatalogText = await catalogList.innerText();
    expect(zhCatalogText).toMatch(/[\u4e00-\u9fff]/);

    // Type an unsaved, deliberately unfinished draft
    const exprInput = page.getByTestId("formula-expression-input");
    const unsavedDraft = `SUM({${fPrice}}, {${fQty}}`;
    await exprInput.fill(unsavedDraft);
    await expect(exprInput).toHaveValue(unsavedDraft);

    // Toggle Fullscreen -> verify data-fullscreen="true" & draft intact -> exit fullscreen -> verify "false" & draft intact
    await page.getByTestId("formula-fullscreen-btn").click();
    await expect(modal).toHaveAttribute("data-fullscreen", "true");
    await expect(exprInput).toHaveValue(unsavedDraft);

    await page.getByTestId("formula-fullscreen-btn").click();
    await expect(modal).toHaveAttribute("data-fullscreen", "false");
    await expect(exprInput).toHaveValue(unsavedDraft);

    // Test 5 (part 1): Axe-core on FormulaEditorModal in zh-CN
    await runAxe(page);

    // Switch locale to English via tool-avatar (closing popover!) -> verify UI & catalog switch while draft is untouched!
    await switchLocale(page, "en");
    await expect(page.getByTestId("formula-save-btn")).toContainText("Save Formula");
    await expect(page.getByTestId("formula-validate-btn")).toContainText("Validate");
    const enCatalogText = await catalogList.innerText();
    expect(enCatalogText).not.toEqual(zhCatalogText);
    expect(enCatalogText).toMatch(/[A-Za-z]{3,}/);
    await expect(exprInput).toHaveValue(unsavedDraft);

    // Test 5 (part 2): Axe-core on FormulaEditorModal in en
    await runAxe(page);

    // Switch back to zh-CN -> draft still intact
    await switchLocale(page, "zh-CN");
    await expect(page.getByTestId("formula-save-btn")).toContainText("保存公式");
    await expect(exprInput).toHaveValue(unsavedDraft);

    // -------------------------------------------------------------------------
    // Test 2: Invalid Syntax Exact Line:Col Error & Save Blocked
    // -------------------------------------------------------------------------
    await exprInput.fill("1 +\n@bad");
    await page.getByTestId("formula-validate-btn").click();

    const errBanner = page.getByTestId("formula-error-banner");
    await expect(errBanner).toBeVisible();
    const errLine = Number(await errBanner.getAttribute("data-error-line"));
    const errCol = Number(await errBanner.getAttribute("data-error-col"));
    expect(errLine).toBeGreaterThanOrEqual(2);
    expect(errCol).toBeGreaterThanOrEqual(1);
    await expect(page.getByTestId("formula-error-position")).toContainText(`${errLine}:${errCol}`);
    await expect(page.getByTestId("formula-save-btn")).toBeDisabled();

    // -------------------------------------------------------------------------
    // Test 3: Valid Formula Save + Field Rename Preserves Reference
    // -------------------------------------------------------------------------
    await exprInput.fill(`{${fPrice}} * {${fQty}}`);
    await page.getByTestId("formula-validate-btn").click();
    await expect(page.getByTestId("formula-valid-banner")).toBeVisible();
    await expect(page.getByTestId("formula-save-btn")).toBeEnabled();

    await page.getByTestId("formula-save-btn").click();
    await expect(modal).toBeHidden();

    // Rename `price` field to "Unit Price" via API
    const schemaBeforeRename = await page.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}`,
    );
    expect(schemaBeforeRename.status()).toBe(200);
    const verBeforeRename = (await schemaBeforeRename.json()).table.schema_version as number;

    const renameResp = await page.request.patch(
      `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields/${fPrice}`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          name: "Unit Price",
          expected_schema_version: verBeforeRename,
        },
      },
    );
    expect(renameResp.status()).toBe(200);

    // Refresh table & re-open FormulaEditorModal on `total` -> displays `{Unit Price}` & still valid!
    await page.getByTestId("refresh-table-btn").click();
    await expect(page.getByTestId(`field-name-${fPrice}`)).toHaveText("Unit Price");

    await page.getByTestId(`field-edit-formula-${fTotal}`).click();
    await expect(modal).toBeVisible();
    await expect(exprInput).toHaveValue(/\{Unit Price\}/);
    await expect(page.getByTestId("formula-valid-banner")).toBeVisible();
    await page.getByTestId("formula-close-btn").click();
    await expect(modal).toBeHidden();

    // -------------------------------------------------------------------------
    // Test 4: Cycle Detection Shows Full Cycle Path & Blocks Save
    // -------------------------------------------------------------------------
    // Save grand = {fTotal} + 1
    await page.getByTestId(`field-edit-formula-${fGrand}`).click();
    await expect(modal).toBeVisible();
    await exprInput.fill(`{${fTotal}} + 1`);
    await page.getByTestId("formula-validate-btn").click();
    await expect(page.getByTestId("formula-valid-banner")).toBeVisible();
    await expect(page.getByTestId("formula-save-btn")).toBeEnabled();
    await page.getByTestId("formula-save-btn").click();
    await expect(modal).toBeHidden();

    // Re-open total and enter {fGrand} + 1 -> cycle detected, full path shown, Save blocked!
    await page.getByTestId(`field-edit-formula-${fTotal}`).click();
    await expect(modal).toBeVisible();
    await exprInput.fill(`{${fGrand}} + 1`);
    await page.getByTestId("formula-validate-btn").click();

    const cycleBanner = page.getByTestId("formula-cycle-banner");
    await expect(cycleBanner).toBeVisible();
    await expect(cycleBanner).toContainText(/total/i);
    await expect(cycleBanner).toContainText(/grand/i);
    await expect(page.getByTestId("formula-save-btn")).toBeDisabled();

    await page.getByTestId("formula-close-btn").click();
    await expect(modal).toBeHidden();

    await ctx.close();
  });
});
