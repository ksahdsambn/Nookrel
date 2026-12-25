import { expect, test, type Locator, type Page } from "./support/v030";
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

interface ApiComputedCellMeta {
  status: "fresh" | "stale" | "error" | "redacted";
  recalc_seq: number;
  error_code?: string;
  error_message?: string;
  last_valid_value?: unknown;
  last_valid_at_ms?: number | null;
}

interface ApiRecordItem {
  record_uid: string;
  version: number;
  values: Record<string, unknown>;
  computed_meta?: Record<string, ApiComputedCellMeta>;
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

async function patchRecordValues(
  page: Page,
  origin: string,
  csrf: string,
  projectUid: string,
  tableUid: string,
  recordUid: string,
  values: Record<string, unknown>,
): Promise<ApiRecordItem> {
  const getResp = await page.request.get(
    `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records/${recordUid}`,
  );
  expect(getResp.status()).toBe(200);
  const getJson = await getResp.json();
  const detail = getJson.detail ?? getJson;
  const currentVersion = detail.record.version as number;
  const schemaVersion = (detail.schema_version ?? 1) as number;

  const patchResp = await page.request.patch(
    `${BASE}/api/v1/projects/${projectUid}/tables/${tableUid}/records/${recordUid}`,
    {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        values,
        expected_version: currentVersion,
        expected_schema_version: schemaVersion,
      },
    },
  );
  expect(patchResp.status(), `patch record: ${await patchResp.text()}`).toBe(200);
  return (await patchResp.json()).record as ApiRecordItem;
}

test.describe("T079 Incremental Recalc, Stale Badges, Error Recovery, Field Delete Impact/Replace & Sensitive Anti-Leakage", () => {
  test("verifies stale->fresh recalc, error last_valid_value & timestamp recovery, viewer anti-leakage, dependency impact cancel/replace, bilingual & axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageViewer = await ctxViewer.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin, Viewer, Project
    // -------------------------------------------------------------------------
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T079 Team",
          admin_username: "admin79",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin79", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const viewerUsername = `viewer79_${suf}`;
    const uResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: viewerUsername,
        password: "ViewerPassword123!",
        display_name: "Viewer 79",
      },
    });
    expect(uResp.status()).toBe(201);
    const viewerUid = (await uResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T079 Recalc & Deps-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const projectUid = (await projResp.json()).project.project_uid as string;

    const memResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(memResp.status()).toBe(200);

    // -------------------------------------------------------------------------
    // 1. Seed `Metrics` table, sensitive policy, formulas, saved view, and `Summary` table w/ relation + rollup
    // -------------------------------------------------------------------------
    const metricsTblResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Metrics",
          fields: [
            { name: "label", field_type: "text", is_primary: true },
            { name: "amount", field_type: "decimal", config: { scale: 2, rounding: "half_up" } },
            { name: "divisor", field_type: "integer" },
            {
              name: "alt_amount",
              field_type: "decimal",
              config: { scale: 2, rounding: "half_up" },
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
    expect(metricsTblResp.status()).toBe(201);
    const metricsTblJson = await metricsTblResp.json();
    const metricsTableUid = metricsTblJson.table.table_uid as string;
    const metricsInitFields = metricsTblJson.table.fields as ApiFieldDef[];
    const metricFieldByName = (name: string): string =>
      metricsInitFields.find((f) => f.name === name)!.field_uid;

    const fLabel = metricFieldByName("label");
    const fAmount = metricFieldByName("amount");
    const fDivisor = metricFieldByName("divisor");
    const fAltAmount = metricFieldByName("alt_amount");
    const fSecretMargin = metricFieldByName("secret_margin");
    const metricsSchemaVer = metricsTblJson.table.schema_version as number;

    // Configure admin-only sensitive policy on Metrics.secret_margin
    const sensPatchResp = await pageAdmin.request.patch(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/fields/${fSecretMargin}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          expected_schema_version: metricsSchemaVer,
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

    // Formula fields on Metrics
    const fRate = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      metricsTableUid,
      "rate",
      "{amount} / {divisor}",
    );
    const fSecretRate = await createAndSaveFormulaField(
      pageAdmin,
      origin,
      csrfAdm,
      projectUid,
      metricsTableUid,
      "secret_rate",
      "({secret_margin} * 2) / {divisor}",
    );

    // Saved view filtering & sorting on `amount`
    const viewResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/views`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Amount Filtered View",
          view_type: "grid",
          scope: "shared",
          config: {
            filter: {
              logic: "and",
              nodes: [
                {
                  kind: "condition",
                  field_uid: fAmount,
                  operator: "gt",
                  value: 0,
                  values: [],
                  relative_date: null,
                },
              ],
            },
            sorts: [{ field_uid: fAmount, direction: "desc", nulls_last: true }],
            groups: [],
          },
        },
      },
    );
    expect(viewResp.status(), `create saved view: ${await viewResp.text()}`).toBeLessThan(300);

    // Second table `Summary` with relation to `Metrics` and rollup summing `amount`
    const sumTblResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Summary",
          fields: [{ name: "title", field_type: "text", is_primary: true }],
        },
      },
    );
    expect(sumTblResp.status()).toBe(201);
    const sumTblJson = await sumTblResp.json();
    const summaryTableUid = sumTblJson.table.table_uid as string;
    const fSumTitle = (sumTblJson.table.fields as ApiFieldDef[])[0]!.field_uid;

    const relResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${summaryTableUid}/relations`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "MetricItems",
          target_table_uid: metricsTableUid,
          cardinality: "one_to_many",
          is_bidirectional: true,
          reverse_field_name: "SummaryRef",
        },
      },
    );
    expect(relResp.status()).toBeLessThan(300);
    const relJson = await relResp.json();
    const fSumMetricsRel = (relJson.source_field_uid ??
      relJson.relation?.relation_field_uid) as string;
    expect(fSumMetricsRel).toBeTruthy();

    const sumSchemaResp = await pageAdmin.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${summaryTableUid}`,
    );
    expect(sumSchemaResp.status()).toBe(200);
    const sumSchemaVer = (await sumSchemaResp.json()).table.schema_version as number;

    const rollupResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${summaryTableUid}/fields`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "amount_sum",
          field_type: "rollup",
          config: {
            relation_field_uid: fSumMetricsRel,
            target_field_uid: fAmount,
            op: "sum",
          },
          expected_schema_version: sumSchemaVer,
        },
      },
    );
    expect(rollupResp.status(), `create rollup: ${await rollupResp.text()}`).toBeLessThan(300);

    // -------------------------------------------------------------------------
    // 2. Seed record M1 on Metrics & S1 on Summary linked to M1
    // -------------------------------------------------------------------------
    const m1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fLabel]: "M1",
            [fAmount]: "100.00",
            [fDivisor]: 2,
            [fAltAmount]: "300.00",
            [fSecretMargin]: "999.00",
          },
        },
      },
    );
    expect(m1Resp.status()).toBe(201);
    const m1Uid = (await m1Resp.json()).record.record_uid as string;

    const s1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${summaryTableUid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { values: { [fSumTitle]: "Q1 Summary" } },
      },
    );
    expect(s1Resp.status()).toBe(201);
    const s1Uid = (await s1Resp.json()).record.record_uid as string;

    const linkResp = await pageAdmin.request.put(
      `${BASE}/api/v1/projects/${projectUid}/tables/${summaryTableUid}/records/${s1Uid}/relations/${fSumMetricsRel}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { target_record_uids: [m1Uid] },
      },
    );
    expect(linkResp.status()).toBeLessThan(300);

    // -------------------------------------------------------------------------
    // 3. Verify `rate` shows 50 (`fresh`) in Grid & RecordDetailDrawer
    // -------------------------------------------------------------------------
    await pageAdmin.goto(`${BASE}/projects/${projectUid}/tables`);
    await expect(pageAdmin.getByTestId("tables-workspace")).toBeVisible();
    await pageAdmin.getByTestId(`table-tab-${metricsTableUid}`).click();
    await expect(pageAdmin.getByTestId("active-table-name")).toHaveText("Metrics");

    const rateCellFresh = await scrollToGridCell(pageAdmin, m1Uid, fRate);
    await expect(rateCellFresh).toHaveAttribute("data-computed-status", "fresh");
    await expect(rateCellFresh).toContainText(/50(?:\.0+)?/);

    await pageAdmin.getByTestId(`grid-row-detail-${m1Uid}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId(`record-derived-field-${fRate}`)).toHaveAttribute(
      "data-computed-status",
      "fresh",
    );
    await expect(pageAdmin.getByTestId(`record-detail-field-${fRate}`)).toContainText(
      /50(?:\.0+)?/,
    );
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeHidden();

    // -------------------------------------------------------------------------
    // 4. Mark stale via POST .../formulas/recalc -> verify stale badge in Grid & Drawer
    // -------------------------------------------------------------------------
    const markStaleResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/formulas/recalc`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          mode: "mark_stale",
          changed_field_uids: [fDivisor],
        },
      },
    );
    expect(markStaleResp.status(), await markStaleResp.text()).toBeLessThan(300);

    await pageAdmin.getByTestId("refresh-table-btn").click();
    const rateCellStale = await scrollToGridCell(pageAdmin, m1Uid, fRate);
    await expect(rateCellStale).toHaveAttribute("data-computed-status", "stale");
    const staleBadge = pageAdmin.getByTestId(`computed-stale-${m1Uid}-${fRate}`);
    await expect(staleBadge).toBeVisible();
    await expect(staleBadge).toHaveAttribute("data-computed-status", "stale");
    await expect(staleBadge).toContainText("待重算");

    await pageAdmin.getByTestId(`grid-row-detail-${m1Uid}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId(`record-derived-field-${fRate}`)).toHaveAttribute(
      "data-computed-status",
      "stale",
    );
    const detailStaleBadge = pageAdmin.getByTestId(`detail-computed-stale-${fRate}`);
    await expect(detailStaleBadge).toBeVisible();
    await expect(detailStaleBadge).toContainText("待重算");
    await runAxe(pageAdmin);
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeHidden();

    // -------------------------------------------------------------------------
    // 5. Recalc -> verify `fresh` returns
    // -------------------------------------------------------------------------
    const recalcResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/formulas/recalc`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { mode: "recalc" },
      },
    );
    expect(recalcResp.status(), await recalcResp.text()).toBeLessThan(300);

    await pageAdmin.getByTestId("refresh-table-btn").click();
    const rateCellRecalc = await scrollToGridCell(pageAdmin, m1Uid, fRate);
    await expect(rateCellRecalc).toHaveAttribute("data-computed-status", "fresh");
    await expect(pageAdmin.getByTestId(`computed-stale-${m1Uid}-${fRate}`)).toHaveCount(0);
    await expect(rateCellRecalc).toContainText(/50(?:\.0+)?/);

    // -------------------------------------------------------------------------
    // 6. Update M1.divisor = 0 -> verify `error` + preserved `last_valid_value` (50) & timestamp
    // -------------------------------------------------------------------------
    await patchRecordValues(pageAdmin, origin, csrfAdm, projectUid, metricsTableUid, m1Uid, {
      [fDivisor]: 0,
    });
    await pageAdmin.getByTestId("refresh-table-btn").click();

    const rateCellErr = await scrollToGridCell(pageAdmin, m1Uid, fRate);
    await expect(rateCellErr).toHaveAttribute("data-computed-status", "error");
    await expect(rateCellErr.locator("[data-derived-error]")).toBeVisible();
    const gridLastValid = pageAdmin.getByTestId(`computed-last-valid-${m1Uid}-${fRate}`);
    await expect(gridLastValid).toBeVisible();
    await expect(gridLastValid).toContainText(/50(?:\.0+)?/);
    const gridLastValidTitle = await gridLastValid.getAttribute("title");
    expect(gridLastValidTitle).toBeTruthy();

    // Verify computed-state endpoint for Admin
    const stateAdmResp = await pageAdmin.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/records/${m1Uid}/computed-state`,
    );
    expect(stateAdmResp.status()).toBe(200);
    const stateAdmJson = (await stateAdmResp.json()) as {
      computed_meta: Record<string, ApiComputedCellMeta>;
    };
    expect(stateAdmJson.computed_meta[fRate]?.status).toBe("error");
    expect(String(stateAdmJson.computed_meta[fRate]?.last_valid_value)).toMatch(/50/);
    expect(stateAdmJson.computed_meta[fRate]?.last_valid_at_ms).toBeTruthy();

    // Verify RecordDetailDrawer displays error + last_valid_value + last_valid_at_ms
    await pageAdmin.getByTestId(`grid-row-detail-${m1Uid}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId(`record-derived-field-${fRate}`)).toHaveAttribute(
      "data-computed-status",
      "error",
    );
    await expect(pageAdmin.getByTestId(`record-detail-field-${fRate}`)).toHaveAttribute(
      "data-derived-error",
      /.+/,
    );
    const detailLastValid = pageAdmin.getByTestId(`detail-computed-last-valid-${fRate}`);
    await expect(detailLastValid).toBeVisible();
    await expect(detailLastValid).toContainText(/50(?:\.0+)?/);
    const detailLastValidAt = pageAdmin.getByTestId(`detail-computed-last-valid-at-${fRate}`);
    await expect(detailLastValidAt).toBeVisible();
    expect((await detailLastValidAt.innerText()).trim().length).toBeGreaterThan(0);
    await runAxe(pageAdmin);
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeHidden();

    // -------------------------------------------------------------------------
    // 7. Dual-Context Viewer Anti-Leakage (even under divisor=0 error, ZERO 999 / 1998!)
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
    await pageViewer.getByTestId(`table-tab-${metricsTableUid}`).click();
    await expect(pageViewer.getByTestId("active-table-name")).toHaveText("Metrics");

    const viewerSecretCell = await scrollToGridCell(pageViewer, m1Uid, fSecretRate);
    await expect(viewerSecretCell).toHaveAttribute("data-computed-status", "redacted");
    await expect(viewerSecretCell.locator('[data-redacted="true"]')).toBeVisible();
    await expect(viewerSecretCell).toContainText("受限内容");
    await expect(pageViewer.getByTestId(`computed-last-valid-${m1Uid}-${fSecretRate}`)).toHaveCount(
      0,
    );

    const viewerBodyText = await pageViewer.locator("body").innerText();
    const viewerHtml = await pageViewer.getByTestId("tables-workspace").innerHTML();
    expect(viewerBodyText).not.toContain("999");
    expect(viewerBodyText).not.toContain("1998");
    expect(viewerHtml).not.toContain("999");
    expect(viewerHtml).not.toContain("1998");

    // Verify Viewer API responses (records & computed-state) contain ZERO secret or last_valid_value
    const viewerRecsResp = await pageViewer.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/records?limit=50`,
    );
    expect(viewerRecsResp.status()).toBe(200);
    const viewerRecsRaw = await viewerRecsResp.text();
    const viewerRecsPayload = JSON.parse(viewerRecsRaw) as {
      records: Array<{ values?: unknown; computed_meta?: unknown }>;
    };
    const viewerValuesAndMeta = JSON.stringify(
      viewerRecsPayload.records.map((r) => ({
        values: r.values,
        computed_meta: r.computed_meta,
      })),
    );
    expect(viewerValuesAndMeta).not.toContain("999");
    expect(viewerValuesAndMeta).not.toContain("1998");

    const viewerStateResp = await pageViewer.request.get(
      `${BASE}/api/v1/projects/${projectUid}/tables/${metricsTableUid}/records/${m1Uid}/computed-state`,
    );
    expect(viewerStateResp.status()).toBe(200);
    const viewerStateRaw = await viewerStateResp.text();
    expect(viewerStateRaw).not.toContain("999");
    expect(viewerStateRaw).not.toContain("1998");
    const viewerStateJson = JSON.parse(viewerStateRaw) as {
      computed_meta: Record<string, ApiComputedCellMeta>;
    };
    expect(viewerStateJson.computed_meta[fSecretRate]?.status).toBe("redacted");
    expect(viewerStateJson.computed_meta[fSecretRate]?.last_valid_value ?? null).toBeNull();

    // Verify Viewer RecordDetailDrawer shows redacted with zero leakage + axe-core
    await pageViewer.getByTestId(`grid-row-detail-${m1Uid}`).click();
    await expect(pageViewer.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageViewer.getByTestId(`record-derived-field-${fSecretRate}`)).toHaveAttribute(
      "data-computed-status",
      "redacted",
    );
    await expect(pageViewer.getByTestId(`record-detail-field-${fSecretRate}`)).toHaveAttribute(
      "data-redacted",
      "true",
    );
    await expect(pageViewer.getByTestId(`detail-computed-last-valid-${fSecretRate}`)).toHaveCount(
      0,
    );
    const viewerDrawerHtml = await pageViewer.getByTestId("record-detail-drawer").innerHTML();
    expect(viewerDrawerHtml).not.toContain("999");
    expect(viewerDrawerHtml).not.toContain("1998");
    await runAxe(pageViewer);
    await pageViewer.getByTestId("record-detail-close").click();
    await expect(pageViewer.getByTestId("record-detail-drawer")).toBeHidden();
    await runAxe(pageViewer);

    // -------------------------------------------------------------------------
    // 8. Update M1.divisor = 4 -> verify `rate` recovers cleanly to 25 (`fresh`), error badge gone
    // -------------------------------------------------------------------------
    await patchRecordValues(pageAdmin, origin, csrfAdm, projectUid, metricsTableUid, m1Uid, {
      [fDivisor]: 4,
    });
    await pageAdmin.getByTestId("refresh-table-btn").click();

    const rateCellRecovered = await scrollToGridCell(pageAdmin, m1Uid, fRate);
    await expect(rateCellRecovered).toHaveAttribute("data-computed-status", "fresh");
    await expect(rateCellRecovered.locator("[data-derived-error]")).toHaveCount(0);
    await expect(pageAdmin.getByTestId(`computed-last-valid-${m1Uid}-${fRate}`)).toHaveCount(0);
    await expect(rateCellRecovered).toContainText(/25(?:\.0+)?/);

    // -------------------------------------------------------------------------
    // 9. Open Delete Field Preview for `amount` -> lists formula, view, rollup -> Cancel preserves all
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId(`field-settings-btn-${fAmount}`).click();
    await expect(pageAdmin.getByTestId(`field-settings-panel-${fAmount}`)).toBeVisible();
    await pageAdmin.getByTestId(`field-delete-btn-${fAmount}`).click();

    const delPreview = pageAdmin.getByTestId("field-delete-preview-panel");
    await expect(delPreview).toBeVisible();
    const depsList = pageAdmin.getByTestId("field-delete-deps-list");
    await expect(depsList).toBeVisible();
    await expect(depsList.locator('[data-dep-kind="formula"]').first()).toBeVisible();
    await expect(
      depsList
        .locator('[data-dep-kind="view_filter"], [data-dep-kind="view_sort"], [data-dep-kind="view"]')
        .first(),
    ).toBeVisible();
    await expect(depsList.locator('[data-dep-kind="rollup"]').first()).toBeVisible();
    await expect(depsList).toContainText("rate");
    await expect(depsList).toContainText("Amount Filtered View");
    await expect(depsList).toContainText("amount_sum");

    // Confirm button is blocked until a replacement field is chosen
    await expect(pageAdmin.getByTestId("field-delete-confirm-btn")).toBeDisabled();

    // Check bilingual switch + axe-core while Delete Preview is open!
    await runAxe(pageAdmin);
    await switchLocale(pageAdmin, "en");
    await expect(pageAdmin.getByTestId("field-delete-preview-panel")).toContainText(
      "Field Deletion Impact Preview",
    );
    await expect(depsList).toContainText("Formula");
    await expect(depsList).toContainText("View");
    await expect(depsList).toContainText("Rollup");
    await runAxe(pageAdmin);
    await switchLocale(pageAdmin, "zh-CN");
    await expect(depsList).toContainText("公式");
    await expect(depsList).toContainText("视图");
    await expect(depsList).toContainText("汇总统计");

    // Cancel must perform zero writes: `amount` still exists and `rate` remains 25
    await pageAdmin.getByTestId("field-delete-cancel-btn").click();
    await expect(delPreview).toBeHidden();
    await expect(pageAdmin.getByTestId(`field-row-${fAmount}`)).toBeVisible();
    const rateAfterCancel = await scrollToGridCell(pageAdmin, m1Uid, fRate);
    await expect(rateAfterCancel).toContainText(/25(?:\.0+)?/);

    // -------------------------------------------------------------------------
    // 10. Re-open Delete Field Preview -> replace `amount` with `alt_amount` -> `rate` becomes 75
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId(`field-delete-btn-${fAmount}`).click();
    await expect(delPreview).toBeVisible();
    await pageAdmin.getByTestId("field-delete-replacement-select").selectOption(fAltAmount);
    await expect(pageAdmin.getByTestId("field-delete-confirm-btn")).toBeEnabled();
    await pageAdmin.getByTestId("field-delete-confirm-btn").click();

    await expect(pageAdmin.getByTestId(`field-row-${fAmount}`)).toBeHidden();
    const rateAfterReplace = await scrollToGridCell(pageAdmin, m1Uid, fRate);
    await expect(rateAfterReplace).toHaveAttribute("data-computed-status", "fresh");
    await expect(rateAfterReplace).toContainText(/75(?:\.0+)?/);

    // -------------------------------------------------------------------------
    // 11. Bilingual (zh-CN <-> en) Toggle & Axe-Core Final Verification
    // -------------------------------------------------------------------------
    await runAxe(pageAdmin);
    await switchLocale(pageAdmin, "en");
    await expect(pageAdmin.getByTestId("tables-workspace")).toContainText("New Record");
    await runAxe(pageAdmin);
    await switchLocale(pageAdmin, "zh-CN");
    await expect(pageAdmin.getByTestId("tables-workspace")).toContainText("新增记录");
    await runAxe(pageAdmin);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
