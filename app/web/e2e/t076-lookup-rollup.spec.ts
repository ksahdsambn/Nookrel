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

async function createDerivedFieldViaUi(
  page: import("@playwright/test").Page,
  opts: {
    kind: "lookup" | "rollup";
    name: string;
    relationFieldUid: string;
    targetFieldUid: string;
    op?: "count" | "count_unique" | "sum" | "avg" | "min" | "max";
  },
): Promise<void> {
  await page.getByTestId("table-add-derived-btn").click();
  await expect(page.getByTestId("derived-field-form")).toBeVisible();
  await page.getByTestId("derived-kind-select").selectOption(opts.kind);
  await page.getByTestId("derived-name-input").fill(opts.name);
  await page.getByTestId("derived-relation-select").selectOption(opts.relationFieldUid);

  const targetSelect = page.getByTestId("derived-target-field-select");
  await expect(targetSelect).toBeEnabled();
  await expect(targetSelect.locator(`option[value="${opts.targetFieldUid}"]`)).toHaveCount(1);
  await targetSelect.selectOption(opts.targetFieldUid);

  if (opts.kind === "rollup" && opts.op) {
    await expect(page.getByTestId("derived-rollup-op-select")).toBeVisible();
    await page.getByTestId("derived-rollup-op-select").selectOption(opts.op);
  }

  await page.getByTestId("derived-create-submit-btn").click();
  await expect(page.getByTestId("derived-field-form")).toBeHidden();
  await expect(page.getByTestId("field-list")).toContainText(opts.name);
}

test.describe("T076 Lookup & Rollup Derived Fields (PRD §7.4, Sensitive Anti-Leakage, Bilingual & Axe)", () => {
  test("verifies UI lookup/rollup creation, rename propagation, +$30 add & transfer arithmetic, dual-context sensitive anti-leakage, bilingual switch & axe", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageViewer = await ctxViewer.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin (owner), Member B (viewer), Project, Suppliers & Assets
    // -------------------------------------------------------------------------
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T076 Team",
          admin_username: "admin76",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin76", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const viewerUsername = `viewer76_${suf}`;
    const uResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: viewerUsername,
        password: "ViewerPassword123!",
        display_name: "Viewer 76",
      },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = (await uResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T076 Lookup Rollup-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const projectUid = (await projResp.json()).project.project_uid as string;

    const memResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    // Suppliers table: name (text) + records S1 ("Supplier Alpha"), S2 ("Supplier Beta")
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
        data: { values: { [fSupName]: "Supplier Alpha" } },
      },
    );
    expect(s1Resp.status()).toBe(201);
    const s1Rec = (await s1Resp.json()).record as ApiRecordItem;
    const s1Uid = s1Rec.record_uid;

    const s2Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fSupName]: "Supplier Beta" } },
      },
    );
    expect(s2Resp.status()).toBe(201);
    const s2Uid = (await s2Resp.json()).record.record_uid as string;

    // Assets table: title (text), price (currency USD), secret_margin (decimal, sensitive admin-only)
    const assetTblResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Assets",
          fields: [
            { name: "title", field_type: "text", is_primary: true },
            {
              name: "price",
              field_type: "currency",
              config: { default_currency: "USD", scale: 2, rounding: "half_up" },
            },
            {
              name: "secret_margin",
              field_type: "decimal",
              config: { scale: 2, rounding: "half_up" },
            },
          ],
        },
      },
    );
    expect(assetTblResp.status()).toBe(201);
    const assetTblJson = await assetTblResp.json();
    const assetsTableUid = assetTblJson.table.table_uid as string;
    const assetInitFields = assetTblJson.table.fields as ApiFieldDef[];
    const fAssetTitle = assetInitFields[0]!.field_uid;
    const fAssetPrice = assetInitFields[1]!.field_uid;
    const fAssetSecret = assetInitFields[2]!.field_uid;
    const assetSchemaVer = assetTblJson.table.schema_version as number;

    // Configure admin-only sensitive policy on Assets.secret_margin (view: admin, edit: admin, export: [], agent: false)
    const sensPatchResp = await pageAdmin.request.patch(
      `${BASE}/api/v1/projects/${projectUid}/tables/${assetsTableUid}/fields/${fAssetSecret}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          expected_schema_version: assetSchemaVer,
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

    // Seed A1 = ("Laptop", USD 100.00, 9999)
    const a1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${assetsTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fAssetTitle]: "Laptop",
            [fAssetPrice]: { amount: "100.00", currency: "USD" },
            [fAssetSecret]: "9999",
          },
        },
      },
    );
    expect(a1Resp.status()).toBe(201);
    const a1Uid = (await a1Resp.json()).record.record_uid as string;

    // Create bidirectional 1:N relation: Suppliers.Assets <-> Assets.Supplier
    const relResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/relations`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Assets",
          target_table_uid: assetsTableUid,
          cardinality: "one_to_many",
          is_bidirectional: true,
          reverse_field_name: "Supplier",
        },
      },
    );
    expect(relResp.status()).toBeLessThan(300);
    const relJson = await relResp.json();
    const fSupAssetsRel = (relJson.source_field_uid ??
      relJson.relation?.relation_field_uid) as string;
    const fAssetSupplierRel = (relJson.reverse_field_uid ??
      relJson.relation?.reverse_field_uid ??
      relJson.relation?.inverse_field_uid) as string;
    expect(fSupAssetsRel).toBeTruthy();
    expect(fAssetSupplierRel).toBeTruthy();

    // Link A1 to S1
    const linkA1Resp = await pageAdmin.request.put(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/records/${s1Uid}/relations/${fSupAssetsRel}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { target_record_uids: [a1Uid] },
      },
    );
    expect(linkA1Resp.status()).toBeLessThan(300);

    // -------------------------------------------------------------------------
    // Test 1: Create Lookup & Rollup via UI + PRD §7.4 Rename, Add $30 & Transfer
    // -------------------------------------------------------------------------
    await pageAdmin.goto(`${BASE}/projects/${projectUid}/tables`);
    await expect(pageAdmin.getByTestId("tables-workspace")).toBeVisible();
    await pageAdmin.getByTestId(`table-tab-${suppliersTableUid}`).click();
    await expect(pageAdmin.getByTestId("active-table-name")).toHaveText("Suppliers");

    // Create rollup "Total Value" (sum of Assets.price)
    await createDerivedFieldViaUi(pageAdmin, {
      kind: "rollup",
      name: "Total Value",
      relationFieldUid: fSupAssetsRel,
      targetFieldUid: fAssetPrice,
      op: "sum",
    });

    // Create rollup "Asset Count" (count of Assets.price)
    await createDerivedFieldViaUi(pageAdmin, {
      kind: "rollup",
      name: "Asset Count",
      relationFieldUid: fSupAssetsRel,
      targetFieldUid: fAssetPrice,
      op: "count",
    });

    // Create sensitive rollup "Secret Sum" (sum of Assets.secret_margin)
    await createDerivedFieldViaUi(pageAdmin, {
      kind: "rollup",
      name: "Secret Sum",
      relationFieldUid: fSupAssetsRel,
      targetFieldUid: fAssetSecret,
      op: "sum",
    });

    // Resolve newly created derived field UIDs on Suppliers
    const supSchemaResp = await pageAdmin.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}`,
    );
    expect(supSchemaResp.status()).toBe(200);
    const supFields = (await supSchemaResp.json()).table.fields as ApiFieldDef[];
    const fTotalValue = supFields.find(
      (f) => f.field_type === "rollup" && f.name === "Total Value",
    )!.field_uid;
    const fAssetCount = supFields.find(
      (f) => f.field_type === "rollup" && f.name === "Asset Count",
    )!.field_uid;
    const fSecretSum = supFields.find(
      (f) => f.field_type === "rollup" && f.name === "Secret Sum",
    )!.field_uid;

    // Verify S1 shows "USD 100.00" and "1", S2 shows empty / "0"
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fTotalValue}`)).toContainText(
      "USD 100.00",
    );
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fAssetCount}`)).toHaveText("1");
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fSecretSum}`)).toContainText("9999");

    await expect(pageAdmin.getByTestId(`grid-cell-${s2Uid}-${fTotalValue}`)).toContainText("USD 0.00");
    await expect(pageAdmin.getByTestId(`grid-cell-${s2Uid}-${fAssetCount}`)).toHaveText("0");

    // Switch to Assets -> create lookup "Supplier Name" targeting Suppliers.name
    await pageAdmin.getByTestId(`table-tab-${assetsTableUid}`).click();
    await expect(pageAdmin.getByTestId("active-table-name")).toHaveText("Assets");

    await createDerivedFieldViaUi(pageAdmin, {
      kind: "lookup",
      name: "Supplier Name",
      relationFieldUid: fAssetSupplierRel,
      targetFieldUid: fSupName,
    });

    const assetSchemaResp = await pageAdmin.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${assetsTableUid}`,
    );
    expect(assetSchemaResp.status()).toBe(200);
    const assetFields = (await assetSchemaResp.json()).table.fields as ApiFieldDef[];
    const fSupplierNameLookup = assetFields.find(
      (f) => f.field_type === "lookup" && f.name === "Supplier Name",
    )!.field_uid;

    // Verify A1 shows "Supplier Alpha"
    await expect(
      pageAdmin.getByTestId(`grid-cell-${a1Uid}-${fSupplierNameLookup}`),
    ).toContainText("Supplier Alpha");

    // PRD §7.4 Step 1: Rename S1 to "Supplier Alpha Prime" via API -> reload Assets -> verify immediate update
    const supRecsNowResp = await pageAdmin.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/records?limit=50`,
    );
    expect(supRecsNowResp.status()).toBe(200);
    const s1Latest = ((await supRecsNowResp.json()).records as ApiRecordItem[]).find(
      (r) => r.record_uid === s1Uid,
    )!;

    const renameS1Resp = await pageAdmin.request.patch(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/records/${s1Uid}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: { [fSupName]: "Supplier Alpha Prime" },
          expected_version: s1Latest.version,
        },
      },
    );
    expect(renameS1Resp.status()).toBe(200);

    await pageAdmin.getByTestId("refresh-table-btn").click();
    await expect(
      pageAdmin.getByTestId(`grid-cell-${a1Uid}-${fSupplierNameLookup}`),
    ).toContainText("Supplier Alpha Prime");

    // PRD §7.4 Step 2: Add A2 ("Monitor", USD 30.00, secret_margin = 7777) linked to S1
    const a2Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${assetsTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fAssetTitle]: "Monitor",
            [fAssetPrice]: { amount: "30.00", currency: "USD" },
            [fAssetSecret]: "7777",
          },
        },
      },
    );
    expect(a2Resp.status()).toBe(201);
    const a2Uid = (await a2Resp.json()).record.record_uid as string;

    const linkA2ToS1Resp = await pageAdmin.request.put(
      `${BASE}/api/v1/projects/${projectUid}/tables/${assetsTableUid}/records/${a2Uid}/relations/${fAssetSupplierRel}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { target_record_uids: [s1Uid] },
      },
    );
    expect(linkA2ToS1Resp.status()).toBeLessThan(300);

    // Reload Suppliers -> S1 Total Value increased by $30.00 to "USD 130.00" (count = 2), S2 still 0
    await pageAdmin.getByTestId(`table-tab-${suppliersTableUid}`).click();
    await expect(pageAdmin.getByTestId("active-table-name")).toHaveText("Suppliers");
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fTotalValue}`)).toContainText(
      "USD 130.00",
    );
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fAssetCount}`)).toHaveText("2");
    await expect(pageAdmin.getByTestId(`grid-cell-${s2Uid}-${fAssetCount}`)).toHaveText("0");

    // PRD §7.4 Step 3: Transfer A2 ($30.00) from S1 to S2
    const transferA2Resp = await pageAdmin.request.put(
      `${BASE}/api/v1/projects/${projectUid}/tables/${assetsTableUid}/records/${a2Uid}/relations/${fAssetSupplierRel}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { target_record_uids: [s2Uid] },
      },
    );
    expect(transferA2Resp.status()).toBeLessThan(300);

    // Reload Suppliers -> S1 decreased by $30.00 to "USD 100.00" (count = 1), S2 increased to "USD 30.00" (count = 1)
    await pageAdmin.getByTestId("refresh-table-btn").click();
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fTotalValue}`)).toContainText(
      "USD 100.00",
    );
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fAssetCount}`)).toHaveText("1");
    await expect(pageAdmin.getByTestId(`grid-cell-${s2Uid}-${fTotalValue}`)).toContainText(
      "USD 30.00",
    );
    await expect(pageAdmin.getByTestId(`grid-cell-${s2Uid}-${fAssetCount}`)).toHaveText("1");

    // -------------------------------------------------------------------------
    // Test 2: Sensitive Source Anti-Leakage — Dual Context (Admin vs Viewer)
    // -------------------------------------------------------------------------
    // Admin sees Secret Sum numeric values (S1 = 9999, S2 = 7777)
    await expect(pageAdmin.getByTestId(`grid-cell-${s1Uid}-${fSecretSum}`)).toContainText("9999");
    await expect(pageAdmin.getByTestId(`grid-cell-${s2Uid}-${fSecretSum}`)).toContainText("7777");

    // Viewer logs in on Context B -> opens Suppliers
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
    await pageViewer.getByTestId(`table-tab-${suppliersTableUid}`).click();
    await expect(pageViewer.getByTestId("active-table-name")).toHaveText("Suppliers");

    // Viewer sees non-sensitive rollups normally
    await expect(pageViewer.getByTestId(`grid-cell-${s1Uid}-${fTotalValue}`)).toContainText(
      "USD 100.00",
    );
    await expect(pageViewer.getByTestId(`grid-cell-${s2Uid}-${fTotalValue}`)).toContainText(
      "USD 30.00",
    );

    // Viewer's Secret Sum cells MUST render localized redacted badge with data-redacted="true"
    const viewerS1SecretBadge = pageViewer
      .getByTestId(`grid-cell-${s1Uid}-${fSecretSum}`)
      .locator('[data-redacted="true"]');
    const viewerS2SecretBadge = pageViewer
      .getByTestId(`grid-cell-${s2Uid}-${fSecretSum}`)
      .locator('[data-redacted="true"]');
    await expect(viewerS1SecretBadge).toBeVisible();
    await expect(viewerS1SecretBadge).toContainText("受限内容");
    await expect(viewerS2SecretBadge).toBeVisible();
    await expect(viewerS2SecretBadge).toContainText("受限内容");

    // Verify ZERO leakage of "9999" or "7777" in full page text, HTML, and raw API JSON
    const viewerBodyText = await pageViewer.locator("body").innerText();
    const viewerHtml = await pageViewer.content();
    expect(viewerBodyText).not.toContain("9999");
    expect(viewerBodyText).not.toContain("7777");
    expect(viewerHtml).not.toContain("9999");
    expect(viewerHtml).not.toContain("7777");

    const viewerRecordsApiResp = await pageViewer.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${suppliersTableUid}/records?limit=50`,
    );
    expect(viewerRecordsApiResp.status()).toBe(200);
    const viewerRecordsRaw = await viewerRecordsApiResp.text();
    expect(viewerRecordsRaw).not.toContain("9999");
    expect(viewerRecordsRaw).not.toContain("7777");

    // Also verify RecordDetailDrawer for Viewer renders redacted badge with zero leakage
    await pageViewer.getByTestId(`grid-row-detail-${s1Uid}`).click();
    await expect(pageViewer.getByTestId("record-detail-drawer")).toBeVisible();
    const drawerSecret = pageViewer.getByTestId(`record-detail-field-${fSecretSum}`);
    await expect(drawerSecret).toHaveAttribute("data-redacted", "true");
    await expect(drawerSecret).toContainText("受限内容");
    const drawerHtml = await pageViewer.getByTestId("record-detail-drawer").innerHTML();
    expect(drawerHtml).not.toContain("9999");
    expect(drawerHtml).not.toContain("7777");
    await runAxe(pageViewer);
    await pageViewer.getByTestId("record-detail-close").click();
    await expect(pageViewer.getByTestId("record-detail-drawer")).toBeHidden();
    await runAxe(pageViewer);

    // -------------------------------------------------------------------------
    // Test 3: Bilingual (zh-CN <-> en) & Axe-Core (0 critical/serious violations)
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId("table-add-derived-btn").click();
    await expect(pageAdmin.getByTestId("derived-field-form")).toBeVisible();
    await expect(pageAdmin.getByTestId("derived-create-submit-btn")).toContainText("创建衍生字段");
    await runAxe(pageAdmin);

    // Switch zh-CN -> en (closing tool-avatar popover!)
    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");

    await expect(pageAdmin.getByTestId("derived-create-submit-btn")).toContainText(
      "Create Derived Field",
    );
    await runAxe(pageAdmin);

    // Switch en -> zh-CN (closing tool-avatar popover!)
    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "简体中文" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(pageAdmin.getByTestId("derived-create-submit-btn")).toContainText("创建衍生字段");
    await runAxe(pageAdmin);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
