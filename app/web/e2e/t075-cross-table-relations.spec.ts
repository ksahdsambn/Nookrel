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

interface ApiRelationLink {
  target_record_uid: string;
  target_table_uid: string;
  display_label: string | null;
  stale: boolean;
  position: number;
}

test.describe("T075 Same-Project Cross-Table Relations (1:N Bidirectional, Transfer, Soft-Delete Stale & Restore, Cross-Project 403)", () => {
  test("verifies bidirectional relation creation, linking/transfer/unlink consistency, soft-delete stale redaction & restore zero-duplicate reconnect, cross-project 403, bilingual & axe", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const page = await ctx.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin, Project A (Suppliers + Assets) & Project B (ExternalTable)
    // -------------------------------------------------------------------------
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T075 Team",
          admin_username: "admin75",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin75", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const projAResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T075 Project A-${suf}` },
    });
    expect(projAResp.status()).toBe(201);
    const projectA = (await projAResp.json()).project.project_uid as string;

    const projBResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T075 Project B-${suf}` },
    });
    expect(projBResp.status()).toBe(201);
    const projectB = (await projBResp.json()).project.project_uid as string;

    // Seed Project A: Suppliers table with S1, S2
    const supTblResp = await page.request.post(`${BASE}/api/v1/projects/${projectA}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: "Suppliers",
        fields: [{ name: "Name", field_type: "text", is_primary: true }],
      },
    });
    expect(supTblResp.status()).toBe(201);
    const supTblJson = await supTblResp.json();
    const suppliersTableUid = supTblJson.table.table_uid as string;
    const fSupName = (supTblJson.table.fields as ApiFieldDef[])[0]!.field_uid;

    const s1Resp = await page.request.post(
      `${BASE}/api/v1/projects/${projectA}/tables/${suppliersTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fSupName]: "Supplier-1" } },
      },
    );
    expect(s1Resp.status()).toBe(201);
    const s1Uid = (await s1Resp.json()).record.record_uid as string;

    const s2Resp = await page.request.post(
      `${BASE}/api/v1/projects/${projectA}/tables/${suppliersTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fSupName]: "Supplier-2" } },
      },
    );
    expect(s2Resp.status()).toBe(201);
    const s2Uid = (await s2Resp.json()).record.record_uid as string;

    // Seed Project A: Assets table with A1, A2
    const assetTblResp = await page.request.post(`${BASE}/api/v1/projects/${projectA}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: "Assets",
        fields: [{ name: "AssetName", field_type: "text", is_primary: true }],
      },
    });
    expect(assetTblResp.status()).toBe(201);
    const assetTblJson = await assetTblResp.json();
    const assetsTableUid = assetTblJson.table.table_uid as string;
    const fAssetName = (assetTblJson.table.fields as ApiFieldDef[])[0]!.field_uid;

    const a1Resp = await page.request.post(
      `${BASE}/api/v1/projects/${projectA}/tables/${assetsTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fAssetName]: "Asset-1" } },
      },
    );
    expect(a1Resp.status()).toBe(201);
    const a1Uid = (await a1Resp.json()).record.record_uid as string;

    const a2Resp = await page.request.post(
      `${BASE}/api/v1/projects/${projectA}/tables/${assetsTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fAssetName]: "Asset-2" } },
      },
    );
    expect(a2Resp.status()).toBe(201);
    const a2Uid = (await a2Resp.json()).record.record_uid as string;

    // Seed Project B: ExternalTable with E1
    const externalTableName = `ExternalTable_${suf}`;
    const extTblResp = await page.request.post(`${BASE}/api/v1/projects/${projectB}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: externalTableName,
        fields: [{ name: "ExtName", field_type: "text", is_primary: true }],
      },
    });
    expect(extTblResp.status()).toBe(201);
    const extTblJson = await extTblResp.json();
    const externalTableUid = extTblJson.table.table_uid as string;
    const fExtName = (extTblJson.table.fields as ApiFieldDef[])[0]!.field_uid;

    const e1Resp = await page.request.post(
      `${BASE}/api/v1/projects/${projectB}/tables/${externalTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fExtName]: "External-1" } },
      },
    );
    expect(e1Resp.status()).toBe(201);

    // -------------------------------------------------------------------------
    // Test 1: Create Bidirectional 1:N Relation via UI & Verify Both Tables
    // -------------------------------------------------------------------------
    await page.goto(`${BASE}/projects/${projectA}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();
    await page.getByTestId(`table-tab-${suppliersTableUid}`).click();
    await expect(page.getByTestId("active-table-name")).toHaveText("Suppliers");

    await page.getByTestId("table-add-relation-btn").click();
    await expect(page.getByTestId("relation-create-form")).toBeVisible();
    await page.getByTestId("relation-name-input").fill("Assets");
    await page.getByTestId("relation-target-table-select").selectOption(assetsTableUid);
    await page.getByTestId("relation-cardinality-select").selectOption("one_to_many");
    await page.getByTestId("relation-bidirectional-checkbox").check();
    await expect(page.getByTestId("relation-reverse-name-input")).toBeVisible();
    await page.getByTestId("relation-reverse-name-input").fill("Supplier");
    await page.getByTestId("relation-create-submit-btn").click();

    await expect(page.getByTestId("relation-create-form")).toBeHidden();
    await expect(page.getByTestId("field-list")).toContainText("Assets");

    // Resolve created relation field UIDs from both tables
    const supDetailResp = await page.request.get(
      `${BASE}/api/v1/projects/${projectA}/tables/${suppliersTableUid}`,
    );
    expect(supDetailResp.status()).toBe(200);
    const supFields = ((await supDetailResp.json()).table.fields as ApiFieldDef[]);
    const sourceRelField = supFields.find(
      (f) => f.field_type === "relation" && f.name === "Assets",
    );
    expect(sourceRelField).toBeTruthy();
    const sourceFieldUid = sourceRelField!.field_uid;
    await expect(page.getByTestId(`field-name-${sourceFieldUid}`)).toHaveText("Assets");

    // Switch to Assets table and verify reverse relation field "Supplier" exists
    await page.getByTestId(`table-tab-${assetsTableUid}`).click();
    await expect(page.getByTestId("active-table-name")).toHaveText("Assets");
    const assetDetailResp = await page.request.get(
      `${BASE}/api/v1/projects/${projectA}/tables/${assetsTableUid}`,
    );
    expect(assetDetailResp.status()).toBe(200);
    const assetFields = ((await assetDetailResp.json()).table.fields as ApiFieldDef[]);
    const reverseRelField = assetFields.find(
      (f) => f.field_type === "relation" && f.name === "Supplier",
    );
    expect(reverseRelField).toBeTruthy();
    const reverseFieldUid = reverseRelField!.field_uid;
    await expect(page.getByTestId(`field-name-${reverseFieldUid}`)).toHaveText("Supplier");

    // -------------------------------------------------------------------------
    // Test 2: Link, Replace/Transfer & Unlink Bidirectional Consistency
    // -------------------------------------------------------------------------
    await page.getByTestId(`table-tab-${suppliersTableUid}`).click();
    await expect(page.getByTestId("active-table-name")).toHaveText("Suppliers");
    await expect(page.getByTestId(`grid-row-detail-${s1Uid}`)).toBeVisible();
    await page.getByTestId(`grid-row-detail-${s1Uid}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(page.getByTestId(`record-relation-field-${sourceFieldUid}`)).toBeVisible();

    // Link A1 to S1
    await page.getByTestId(`record-relation-select-${sourceFieldUid}`).selectOption(a1Uid);
    await page.getByTestId(`record-relation-add-btn-${sourceFieldUid}`).click();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`),
    ).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`),
    ).toContainText("Asset-1");

    // Also link A2 to S1 and then unlink A2 to verify unlink consistency
    await page.getByTestId(`record-relation-select-${sourceFieldUid}`).selectOption(a2Uid);
    await page.getByTestId(`record-relation-add-btn-${sourceFieldUid}`).click();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a2Uid}`),
    ).toContainText("Asset-2");
    await page.getByTestId(`record-relation-unlink-${sourceFieldUid}-${a2Uid}`).click();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a2Uid}`),
    ).toHaveCount(0);
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`),
    ).toBeVisible();

    await page.getByTestId("record-detail-close").click();
    await expect(page.getByTestId("record-detail-drawer")).toBeHidden();

    // Switch to Assets -> open A1 -> verify reverse link points to S1 ("Supplier-1")
    await page.getByTestId(`table-tab-${assetsTableUid}`).click();
    await expect(page.getByTestId("active-table-name")).toHaveText("Assets");
    await expect(page.getByTestId(`grid-row-detail-${a1Uid}`)).toBeVisible();
    await page.getByTestId(`grid-row-detail-${a1Uid}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${reverseFieldUid}-${s1Uid}`),
    ).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${reverseFieldUid}-${s1Uid}`),
    ).toContainText("Supplier-1");

    // Transfer A1 from S1 to S2 via A1's reverse "Supplier" relation field
    await page.getByTestId(`record-relation-select-${reverseFieldUid}`).selectOption(s2Uid);
    await page.getByTestId(`record-relation-add-btn-${reverseFieldUid}`).click();
    await expect(
      page.getByTestId(`record-relation-link-${reverseFieldUid}-${s2Uid}`),
    ).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${reverseFieldUid}-${s2Uid}`),
    ).toContainText("Supplier-2");
    await expect(
      page.getByTestId(`record-relation-link-${reverseFieldUid}-${s1Uid}`),
    ).toHaveCount(0);

    await page.getByTestId("record-detail-close").click();

    // Switch back to Suppliers -> verify S1 has 0 links and S2 has A1
    await page.getByTestId(`table-tab-${suppliersTableUid}`).click();
    await expect(page.getByTestId("active-table-name")).toHaveText("Suppliers");

    await page.getByTestId(`grid-row-detail-${s1Uid}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`),
    ).toHaveCount(0);
    await page.getByTestId("record-detail-close").click();

    await page.getByTestId(`grid-row-detail-${s2Uid}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`),
    ).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`),
    ).toContainText("Asset-1");
    await page.getByTestId("record-detail-close").click();

    // -------------------------------------------------------------------------
    // Test 3: Soft-Delete Target Preserves Source & Marks Stale -> Restore Reconnects Zero Duplicates
    // -------------------------------------------------------------------------
    const assetsRecsResp = await page.request.get(
      `${BASE}/api/v1/projects/${projectA}/tables/${assetsTableUid}/records?limit=50`,
    );
    expect(assetsRecsResp.status()).toBe(200);
    const a1Rec = ((await assetsRecsResp.json()).records as ApiRecordItem[]).find(
      (r) => r.record_uid === a1Uid,
    );
    expect(a1Rec).toBeTruthy();

    const delA1Resp = await page.request.delete(
      `${BASE}/api/v1/projects/${projectA}/tables/${assetsTableUid}/records/${a1Uid}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { expected_version: a1Rec!.version },
      },
    );
    expect(delA1Resp.status()).toBeLessThan(300);

    // Open S2's RecordDetailDrawer -> S2 exists, link preserved with stale badge & ZERO leaked "Asset-1"
    await page.getByTestId(`grid-row-detail-${s2Uid}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`),
    ).toBeVisible();
    const staleBadge = page.getByTestId(`record-relation-stale-${a1Uid}`);
    await expect(staleBadge).toBeVisible();
    await expect(staleBadge).toHaveAttribute("data-stale", "true");
    await expect(page.getByTestId("record-detail-drawer")).not.toContainText("Asset-1");
    await page.getByTestId("record-detail-close").click();

    // Restore A1 via API -> re-open S2 -> link reconnected with "Asset-1", stale gone, exact count 1
    const restoreResp = await page.request.post(
      `${BASE}/api/v1/projects/${projectA}/tables/${assetsTableUid}/records/${a1Uid}/restore`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {},
      },
    );
    expect(restoreResp.status()).toBe(200);

    await page.getByTestId(`grid-row-detail-${s2Uid}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    const reconnectedLink = page.getByTestId(`record-relation-link-${sourceFieldUid}-${a1Uid}`);
    await expect(reconnectedLink).toHaveCount(1);
    await expect(reconnectedLink).toBeVisible();
    await expect(reconnectedLink).toContainText("Asset-1");
    await expect(page.getByTestId(`record-relation-stale-${a1Uid}`)).toHaveCount(0);

    // Double-check API link list has zero duplicates
    const linksAfterRestoreResp = await page.request.get(
      `${BASE}/api/v1/projects/${projectA}/tables/${suppliersTableUid}/records/${s2Uid}/relations/${sourceFieldUid}`,
    );
    expect(linksAfterRestoreResp.status()).toBe(200);
    const linksAfterRestore = ((await linksAfterRestoreResp.json()).links as ApiRelationLink[]);
    const matchingA1Links = linksAfterRestore.filter((l) => l.target_record_uid === a1Uid);
    expect(matchingA1Links).toHaveLength(1);
    expect(matchingA1Links[0]!.stale).toBe(false);
    expect(matchingA1Links[0]!.display_label).toBe("Asset-1");

    // -------------------------------------------------------------------------
    // Test 4: Cross-Project Forbidden 403 + Bilingual (zh-CN <-> en) + Axe-Core
    // -------------------------------------------------------------------------
    const crossProjResp = await page.request.post(
      `${BASE}/api/v1/projects/${projectA}/tables/${suppliersTableUid}/relations`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "ForbiddenCrossProject",
          target_table_uid: externalTableUid,
          cardinality: "many_to_many",
          is_bidirectional: false,
        },
      },
    );
    expect(crossProjResp.status()).toBe(403);
    const crossProjText = await crossProjResp.text();
    expect(crossProjText).not.toContain(externalTableName);

    // Axe-core on RecordDetailDrawer in zh-CN
    await expect(
      page.getByTestId(`record-relation-unlink-${sourceFieldUid}-${a1Uid}`),
    ).toContainText("解除关联");
    await runAxe(page);

    await page.getByTestId("record-detail-close").click();
    await expect(page.getByTestId("record-detail-drawer")).toBeHidden();

    // Open relation creator & check zh-CN + Axe
    await page.getByTestId("table-add-relation-btn").click();
    await expect(page.getByTestId("relation-create-form")).toBeVisible();
    await expect(page.getByTestId("relation-create-submit-btn")).toContainText("创建关联");
    await runAxe(page);

    // Switch zh-CN -> en (closing tool-avatar popover!)
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");

    // Verify relation creator in English + Axe
    await expect(page.getByTestId("relation-create-submit-btn")).toContainText("Create Relation");
    await runAxe(page);

    // Verify RecordDetailDrawer in English + Axe
    await page.getByTestId(`grid-row-detail-${s2Uid}`).click();
    await expect(page.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(
      page.getByTestId(`record-relation-unlink-${sourceFieldUid}-${a1Uid}`),
    ).toContainText("Unlink");
    await runAxe(page);
    await page.getByTestId("record-detail-close").click();

    // Switch en -> zh-CN (closing tool-avatar popover!)
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "简体中文" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(page.getByTestId("relation-create-submit-btn")).toContainText("创建关联");
    await runAxe(page);

    await ctx.close();
  });
});
