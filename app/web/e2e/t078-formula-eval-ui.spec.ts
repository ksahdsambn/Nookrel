import { expect, test, type Locator, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const BASE = process.env.NOOKREL_E2E_BASE_URL ?? "http://127.0.0.1:18080";
const INIT_TOKEN = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

interface ApiFieldDef {
  field_uid: string;
  name: string;
  field_type: string;
  config?: Record<string, unknown>;
}

interface ApiRecordItem {
  record_uid: string;
  version: number;
  values: Record<string, unknown>;
}

async function runAxe(page: Page): Promise<void> {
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

async function switchLocale(page: Page, target: "zh-CN" | "en"): Promise<void> {
  await page.getByTestId("tool-avatar").click();
  await page.getByRole("button", { name: target === "en" ? "English" : "简体中文" }).click();
  await page.getByTestId("tool-avatar").click();
  await expect(page.locator("html")).toHaveAttribute("lang", target);
}

async function createAndSaveFormulaField(
  page: Page,
  origin: string,
  csrf: string,
  projectUid: string,
  tableUid: string,
  name: string,
  expression: string,
): Promise<string> {
  const schemaResp = await page.request.get(
    `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}`,
  );
  expect(schemaResp.status()).toBe(200);
  const schemaVer = (await schemaResp.json()).table.schema_version as number;

  const createResp = await page.request.post(
    `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields`,
    {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        name,
        field_type: "formula",
        expected_schema_version: schemaVer,
      },
    },
  );
  expect(createResp.status(), `create formula field ${name}`).toBeLessThan(300);
  const createJson = await createResp.json();
  const fieldUid = (createJson.field?.field_uid ??
    (createJson.table?.fields as ApiFieldDef[] | undefined)?.find(
      (f) => f.field_type === "formula" && f.name === name,
    )?.field_uid) as string;
  expect(fieldUid, `field_uid for ${name}`).toBeTruthy();

  const saveResp = await page.request.put(
    `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/fields/${fieldUid}/formula`,
    {
      headers: { origin, "x-csrf-token": csrf },
      data: { expression },
    },
  );
  expect(
    saveResp.status(),
    `save formula ${name}: ${await saveResp.text()}`,
  ).toBeLessThan(300);

  return fieldUid;
}

/**
 * Horizontally sweeps the virtualized grid viewport until the target cell is
 * mounted and visible in the DOM, handling tables with 15+ columns reliably.
 */
async function scrollToGridCell(
  page: Page,
  recordUid: string,
  fieldUid: string,
): Promise<Locator> {
  const cell = page.getByTestId(`grid-cell-${recordUid}-${fieldUid}`);
  if ((await cell.count()) > 0) {
    await expect(cell).toBeVisible();
    return cell;
  }

  const viewport = page.getByTestId("grid-viewport");
  await expect(viewport).toBeVisible();

  const metrics = await viewport.evaluate((el) => ({
    scrollWidth: el.scrollWidth,
    clientWidth: el.clientWidth,
  }));
  const step = Math.max(240, Math.floor(metrics.clientWidth * 0.55));
  const maxLeft = Math.max(0, metrics.scrollWidth - metrics.clientWidth);

  for (let left = 0; left <= maxLeft + step; left += step) {
    const targetLeft = Math.min(left, maxLeft);
    await viewport.evaluate((el, x) => {
      el.scrollLeft = x;
      el.dispatchEvent(new Event("scroll"));
    }, targetLeft);
    await page.waitForTimeout(40);
    if ((await cell.count()) > 0) {
      await expect(cell).toBeVisible();
      return cell;
    }
    if (targetLeft >= maxLeft) break;
  }

  await expect(cell).toBeVisible();
  return cell;
}

test.describe("T078 Formula Evaluation Engine UI & Sensitive Anti-Leakage (Exact Precision, Errors, CJK/Date/Null, Relations, Bilingual & Axe)", () => {
  test("verifies all 8 formula categories, REL_SUM, Grid & RecordDetailDrawer, dual-context Viewer anti-leakage, bilingual switch & axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageViewer = await ctxViewer.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin (owner), Member B (viewer), Project, Suppliers & Items
    // -------------------------------------------------------------------------
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T078 Team",
          admin_username: "admin78",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin78", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const viewerUsername = `viewer78_${suf}`;
    const uResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: viewerUsername,
        password: "ViewerPassword123!",
        display_name: "Viewer 78",
      },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = (await uResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T078 Formula Eval-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const projectUid = (await projResp.json()).project.project_uid as string;

    const memResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    // Suppliers table: name (text) + S1
    const supTblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${projectUid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: "Suppliers",
        fields: [{ name: "name", field_type: "text", is_primary: true }],
      },
    });
    expect(supTblResp.status()).toBe(201);
    const supTblJson = await supTblResp.json();
    const suppliersTableUid = supTblJson.table.table_uid as string;
    const fSupName = (supTblJson.table.fields as ApiFieldDef[])[0]!.field_uid;

    const s1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fSupName]: "Supplier Prime" } },
      },
    );
    expect(s1Resp.status()).toBe(201);
    const s1Uid = (await s1Resp.json()).record.record_uid as string;

    // Items table: 9 source fields covering currency, integer 0, null/empty text, date, sensitive decimal
    const itemsTblResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Items",
          fields: [
            { name: "name", field_type: "text", is_primary: true },
            {
              name: "price_a",
              field_type: "currency",
              config: { default_currency: "USD", scale: 2, rounding: "half_up" },
            },
            {
              name: "price_b",
              field_type: "currency",
              config: { default_currency: "USD", scale: 2, rounding: "half_up" },
            },
            {
              name: "price_cny",
              field_type: "currency",
              config: { default_currency: "CNY", scale: 2, rounding: "half_up" },
            },
            { name: "qty", field_type: "integer" },
            { name: "blank_note", field_type: "text" },
            { name: "empty_note", field_type: "text" },
            { name: "due_date", field_type: "date" },
            {
              name: "secret_val",
              field_type: "decimal",
              config: { scale: 2, rounding: "half_up" },
            },
          ],
        },
      },
    );
    expect(itemsTblResp.status()).toBe(201);
    const itemsTblJson = await itemsTblResp.json();
    const itemsTableUid = itemsTblJson.table.table_uid as string;
    const itemsInitFields = itemsTblJson.table.fields as ApiFieldDef[];
    const itemFieldByName = (name: string): string =>
      itemsInitFields.find((f) => f.name === name)!.field_uid;

    const fItemName = itemFieldByName("name");
    const fPriceA = itemFieldByName("price_a");
    const fPriceB = itemFieldByName("price_b");
    const fPriceCny = itemFieldByName("price_cny");
    const fQty = itemFieldByName("qty");
    const fBlankNote = itemFieldByName("blank_note");
    const fEmptyNote = itemFieldByName("empty_note");
    const fDueDate = itemFieldByName("due_date");
    const fSecretVal = itemFieldByName("secret_val");
    const itemsSchemaVer = itemsTblJson.table.schema_version as number;

    // Configure admin-only sensitive policy on Items.secret_val
    const sensPatchResp = await pageAdmin.request.patch(
      `${BASE}/api/v1/projects/${projectUid}/tables/${itemsTableUid}/fields/${fSecretVal}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          expected_schema_version: itemsSchemaVer,
          config: {
            scale: 2,
            rounding: "half_up",
            sensitive_policy: {
              enabled: true,
              classification: "confidential",
              allow_view_roles: ["team_owner", "team_admin", "project_admin"],
              allow_edit_roles: ["team_owner", "team_admin", "project_admin"],
              allow_export_roles: [],
              allow_outbound: false,
              allow_model: false,
              allow_agent: false,
            },
          },
        },
      },
    );
    expect(sensPatchResp.status()).toBe(200);

    // Create bidirectional 1:N relation: Suppliers.Items <-> Items.Supplier
    const relResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/relations`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Items",
          target_table_uid: itemsTableUid,
          cardinality: "one_to_many",
          is_bidirectional: true,
          reverse_field_name: "Supplier",
        },
      },
    );
    expect(relResp.status()).toBeLessThan(300);
    const relJson = await relResp.json();
    const fSupItemsRel = (relJson.source_field_uid ??
      relJson.relation?.relation_field_uid) as string;
    expect(fSupItemsRel).toBeTruthy();

    // Seed I1 on Items
    const i1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${itemsTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fItemName]: "Item Alpha",
            [fPriceA]: { amount: "0.10", currency: "USD" },
            [fPriceB]: { amount: "0.20", currency: "USD" },
            [fPriceCny]: { amount: "5.00", currency: "CNY" },
            [fQty]: 0,
            [fBlankNote]: null,
            [fEmptyNote]: "",
            [fDueDate]: "2026-01-31",
            [fSecretVal]: "8888",
          },
        },
      },
    );
    expect(i1Resp.status()).toBe(201);
    const i1Uid = (await i1Resp.json()).record.record_uid as string;

    // Link I1 to S1
    const linkResp = await pageAdmin.request.put(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/records/${s1Uid}/relations/${fSupItemsRel}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { target_record_uids: [i1Uid] },
      },
    );
    expect(linkResp.status()).toBeLessThan(300);

    // -------------------------------------------------------------------------
    // 1. Create all 8 formula fields on Items + relation formula on Suppliers
    // -------------------------------------------------------------------------
    const fExactSum = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "exact_sum",
      "{price_a} + {price_b}",
    );
    const fMixedErr = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "mixed_err",
      "{price_a} + {price_cny}",
    );
    const fDivErr = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "div_err",
      "10 / {qty}",
    );
    const fDivSafe = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "div_safe",
      "IFERROR(10 / {qty}, 42)",
    );
    const fCjkLen = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "cjk_len",
      'CONCAT(UPPER("ok"), "-", LEN("服务器A"))',
    );
    const fNextMonth = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "next_month",
      'FORMAT_DATE(DATE_ADD({due_date}, 1, "month"), "YYYY-MM-DD")',
    );
    const fBlankCheck = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "blank_check",
      'CONCAT(IF(ISBLANK({blank_note}), "N", "X"), IF(ISBLANK({qty}), "N", "Z"), IF(ISBLANK(TRIM(" ")), "N", "E"))',
    );
    const fSecretWrap = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      itemsTableUid,
      "secret_wrap",
      "IFERROR({secret_val} * 2, 0)",
    );

    const fRelSumUsd = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      suppliersTableUid,
      "rel_sum_usd",
      `REL_SUM({Items}, "${fPriceA}")`,
    );

    // -------------------------------------------------------------------------
    // 2. Admin UI Verification on Items Grid & FormulaEditorModal Preview
    // -------------------------------------------------------------------------
    await pageAdmin.goto(`${BASE}/projects/${projectUid}/tables`);
    await expect(pageAdmin.getByTestId("tables-workspace")).toBeVisible();
    await pageAdmin.getByTestId(`table-tab-${itemsTableUid}`).click();
    await expect(pageAdmin.getByTestId("active-table-name")).toHaveText("Items");

    // 1. exact_sum: "USD 0.30", NEVER float artifact "0.30000000000000004"
    const exactSumCell = await scrollToGridCell(pageAdmin, i1Uid, fExactSum);
    await expect(exactSumCell).toContainText("USD 0.30");
    await expect(exactSumCell).not.toContainText("0.30000000000000004");

    // 2. mixed_err: data-derived-error="currency.mixed_without_fx"
    const mixedErrCell = await scrollToGridCell(pageAdmin, i1Uid, fMixedErr);
    const mixedErrBadge = mixedErrCell.locator('[data-derived-error="currency.mixed_without_fx"]');
    await expect(mixedErrBadge).toBeVisible();
    await expect(mixedErrBadge).toContainText("多币种未配置汇率，无法合计");

    // 3. div_err: data-derived-error badge (NOT "0"!)
    const divErrCell = await scrollToGridCell(pageAdmin, i1Uid, fDivErr);
    const divErrBadge = divErrCell.locator("[data-derived-error]");
    await expect(divErrBadge).toBeVisible();
    expect((await divErrCell.innerText()).trim()).not.toBe("0");

    // 4. div_safe: "42"
    const divSafeCell = await scrollToGridCell(pageAdmin, i1Uid, fDivSafe);
    await expect(divSafeCell).toHaveText("42");

    // 5. cjk_len: "OK-4"
    const cjkLenCell = await scrollToGridCell(pageAdmin, i1Uid, fCjkLen);
    await expect(cjkLenCell).toHaveText("OK-4");

    // 6. next_month: "2026-02-28"
    const nextMonthCell = await scrollToGridCell(pageAdmin, i1Uid, fNextMonth);
    await expect(nextMonthCell).toHaveText("2026-02-28");

    // 7. blank_check: "NZE" (Null vs 0 vs "")
    const blankCheckCell = await scrollToGridCell(pageAdmin, i1Uid, fBlankCheck);
    await expect(blankCheckCell).toHaveText("NZE");

    // 8. secret_wrap: Admin sees "17776"
    const secretWrapCell = await scrollToGridCell(pageAdmin, i1Uid, fSecretWrap);
    await expect(secretWrapCell).toContainText("17776");

    // Verify FormulaEditorModal preview renders exact currency cleanly ("USD 0.30")
    await pageAdmin.getByTestId(`field-edit-formula-${fExactSum}`).click();
    const formulaModal = pageAdmin.getByTestId("formula-editor-modal");
    await expect(formulaModal).toBeVisible();
    await expect(pageAdmin.getByTestId("formula-valid-banner")).toBeVisible();
    const previewPill = pageAdmin.getByTestId("formula-preview-value");
    if ((await previewPill.count()) > 0) {
      await expect(previewPill).toContainText("USD 0.30");
      await expect(previewPill).not.toContainText("0.30000000000000004");
    }
    await pageAdmin.getByTestId("formula-close-btn").click();
    await expect(formulaModal).toBeHidden();

    // -------------------------------------------------------------------------
    // 3. Admin UI Verification on Items RecordDetailDrawer
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId(`grid-row-detail-${i1Uid}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();

    const drawerExact = pageAdmin.getByTestId(`record-detail-field-${fExactSum}`);
    await expect(drawerExact).toContainText("USD 0.30");
    await expect(drawerExact).not.toContainText("0.30000000000000004");

    const drawerMixed = pageAdmin.getByTestId(`record-detail-field-${fMixedErr}`);
    await expect(drawerMixed).toHaveAttribute("data-derived-error", "currency.mixed_without_fx");

    const drawerDivErr = pageAdmin.getByTestId(`record-detail-field-${fDivErr}`);
    await expect(drawerDivErr).toHaveAttribute("data-derived-error", /.+/);
    expect((await drawerDivErr.innerText()).trim()).not.toBe("0");

    await expect(pageAdmin.getByTestId(`record-detail-field-${fDivSafe}`)).toHaveText("42");
    await expect(pageAdmin.getByTestId(`record-detail-field-${fCjkLen}`)).toHaveText("OK-4");
    await expect(pageAdmin.getByTestId(`record-detail-field-${fNextMonth}`)).toHaveText(
      "2026-02-28",
    );
    await expect(pageAdmin.getByTestId(`record-detail-field-${fBlankCheck}`)).toHaveText("NZE");
    await expect(pageAdmin.getByTestId(`record-detail-field-${fSecretWrap}`)).toContainText(
      "17776",
    );

    await runAxe(pageAdmin);
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeHidden();

    // -------------------------------------------------------------------------
    // 4. Admin UI Verification on Suppliers Relation Formula (REL_SUM)
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId(`table-tab-${suppliersTableUid}`).click();
    await expect(pageAdmin.getByTestId("active-table-name")).toHaveText("Suppliers");
    const relSumCell = await scrollToGridCell(pageAdmin, s1Uid, fRelSumUsd);
    await expect(relSumCell).toContainText("USD 0.10");

    await pageAdmin.getByTestId(`grid-row-detail-${s1Uid}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId(`record-detail-field-${fRelSumUsd}`)).toContainText(
      "USD 0.10",
    );
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeHidden();

    // -------------------------------------------------------------------------
    // 5. Dual-Context Viewer Anti-Leakage Verification (Grid, Drawer & API JSON)
    // -------------------------------------------------------------------------
    const lrView = await pageViewer.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: viewerUsername, password: "ViewerPassword123!" },
      headers: { origin },
    });
    expect(lrView.status()).toBe(200);
    const csrfView = (await lrView.json()).csrf_token as string;
    await pageViewer.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfView },
      data: { locale: "zh-CN" },
    });

    await pageViewer.goto(`${BASE}/projects/${projectUid}/tables`);
    await expect(pageViewer.getByTestId("tables-workspace")).toBeVisible();
    await pageViewer.getByTestId(`table-tab-${itemsTableUid}`).click();
    await expect(pageViewer.getByTestId("active-table-name")).toHaveText("Items");

    // Non-sensitive formulas render accurately for Viewer
    const viewerExactSum = await scrollToGridCell(pageViewer, i1Uid, fExactSum);
    await expect(viewerExactSum).toContainText("USD 0.30");
    const viewerDivSafe = await scrollToGridCell(pageViewer, i1Uid, fDivSafe);
    await expect(viewerDivSafe).toHaveText("42");
    const viewerBlankCheck = await scrollToGridCell(pageViewer, i1Uid, fBlankCheck);
    await expect(viewerBlankCheck).toHaveText("NZE");

    // Sensitive formula `secret_wrap` MUST be redacted (NEVER "17776", "8888", or IFERROR fallback "0"!)
    const viewerSecretCell = await scrollToGridCell(pageViewer, i1Uid, fSecretWrap);
    const viewerSecretBadge = viewerSecretCell.locator('[data-redacted="true"]');
    await expect(viewerSecretBadge).toBeVisible();
    await expect(viewerSecretBadge).toContainText("受限内容");
    expect((await viewerSecretCell.innerText()).trim()).not.toBe("0");

    // Verify ZERO leakage in full page text & HTML
    const viewerBodyText = await pageViewer.locator("body").innerText();
    const viewerHtml = await pageViewer.content();
    expect(viewerBodyText).not.toContain("17776");
    expect(viewerBodyText).not.toContain("8888");
    expect(viewerHtml).not.toContain("17776");
    expect(viewerHtml).not.toContain("8888");

    // Verify ZERO leakage in raw GET /records API JSON + redacted sentinel on secret_wrap
    const viewerRecsResp = await pageViewer.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${itemsTableUid}/records?limit=50`,
    );
    expect(viewerRecsResp.status()).toBe(200);
    const viewerRecsRaw = await viewerRecsResp.text();
    expect(viewerRecsRaw).not.toContain("17776");
    expect(viewerRecsRaw).not.toContain("8888");
    const viewerRecsJson = JSON.parse(viewerRecsRaw) as { records: ApiRecordItem[] };
    const viewerI1 = viewerRecsJson.records.find((r) => r.record_uid === i1Uid);
    expect(viewerI1).toBeTruthy();
    expect(viewerI1!.values[fSecretWrap]).toMatchObject({ __redacted: true });
    expect(viewerI1!.values[fSecretWrap]).not.toBe(0);
    expect(viewerI1!.values[fSecretWrap]).not.toBe("0");

    // Verify Viewer RecordDetailDrawer shows redacted badge with zero leakage + axe-core
    await pageViewer.getByTestId(`grid-row-detail-${i1Uid}`).click();
    await expect(pageViewer.getByTestId("record-detail-drawer")).toBeVisible();
    const viewerDrawerSecret = pageViewer.getByTestId(`record-detail-field-${fSecretWrap}`);
    await expect(viewerDrawerSecret).toHaveAttribute("data-redacted", "true");
    await expect(viewerDrawerSecret).toContainText("受限内容");
    expect((await viewerDrawerSecret.innerText()).trim()).not.toBe("0");

    const viewerDrawerHtml = await pageViewer.getByTestId("record-detail-drawer").innerHTML();
    expect(viewerDrawerHtml).not.toContain("17776");
    expect(viewerDrawerHtml).not.toContain("8888");
    await runAxe(pageViewer);

    await pageViewer.getByTestId("record-detail-close").click();
    await expect(pageViewer.getByTestId("record-detail-drawer")).toBeHidden();
    await runAxe(pageViewer);

    // -------------------------------------------------------------------------
    // 6. Bilingual (zh-CN <-> en) Toggle & Axe-Core on Admin Items View
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId(`table-tab-${itemsTableUid}`).click();
    await expect(pageAdmin.getByTestId("active-table-name")).toHaveText("Items");

    const mixedCellZh = await scrollToGridCell(pageAdmin, i1Uid, fMixedErr);
    await expect(mixedCellZh.locator('[data-derived-error="currency.mixed_without_fx"]')).toContainText(
      "多币种未配置汇率，无法合计",
    );
    await runAxe(pageAdmin);

    // Switch zh-CN -> en (closing tool-avatar popover!)
    await switchLocale(pageAdmin, "en");
    const mixedCellEn = await scrollToGridCell(pageAdmin, i1Uid, fMixedErr);
    await expect(mixedCellEn.locator('[data-derived-error="currency.mixed_without_fx"]')).toContainText(
      "Mixed currencies without FX rate",
    );
    await runAxe(pageAdmin);

    // Switch en -> zh-CN (closing tool-avatar popover!)
    await switchLocale(pageAdmin, "zh-CN");
    const mixedCellZh2 = await scrollToGridCell(pageAdmin, i1Uid, fMixedErr);
    await expect(
      mixedCellZh2.locator('[data-derived-error="currency.mixed_without_fx"]'),
    ).toContainText("多币种未配置汇率，无法合计");
    await runAxe(pageAdmin);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
