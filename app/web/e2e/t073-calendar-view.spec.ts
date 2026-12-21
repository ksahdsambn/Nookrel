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
}

interface ApiRecordItem {
  record_uid: string;
  version: number;
  values: Record<string, unknown>;
}

interface ApiViewSummary {
  view_uid: string;
  name: string;
  view_type: string;
  scope: string;
  is_default: boolean;
  is_favorite: boolean;
  can_edit: boolean;
}

async function fetchAllRecordsMap(
  page: import("@playwright/test").Page,
  puid: string,
  tuid: string,
): Promise<Map<string, ApiRecordItem>> {
  const resp = await page.request.get(
    `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records?limit=50`,
  );
  expect(resp.status()).toBe(200);
  const data = (await resp.json()) as { records: ApiRecordItem[] };
  return new Map(data.records.map((r) => [r.record_uid, r]));
}

test.describe("T073 Structured Table Calendar View & T071 View Ops Regression", () => {
  test("verifies single/range calendar, month/week switch, unscheduled drag, reschedule & Grid parity, end<start rejection, common view ops, viewer readonly, bilingual & axe", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const nowYm = new Date().toISOString().slice(0, 7);
    const d10 = `${nowYm}-10`;
    const d12 = `${nowYm}-12`;
    const d15 = `${nowYm}-15`;
    const d18 = `${nowYm}-18`;
    const d19 = `${nowYm}-19`;
    const d20 = `${nowYm}-20`;
    const d22 = `${nowYm}-22`;

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageViewer = await ctxViewer.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin (owner), Member B (viewer), Project, Table & 3 Records
    // -------------------------------------------------------------------------
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T073 Team",
          admin_username: "admin73",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin73", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const viewerName = `viewer_cal_${suf}`;
    const uBResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: viewerName,
        password: "ViewerPassword123!",
        display_name: "Member B Calendar Viewer",
      },
    });
    expect(uBResp.status()).toBe(201);
    const viewerUid = (await uBResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T073 日历视图项目-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const addBResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(addBResp.status()).toBe(200);

    // Table with title, start_date (date), end_date (date)
    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: `T073 发布排期表-${suf}`,
        fields: [
          { name: "标题", field_type: "text", is_primary: true },
          { name: "开始日期", field_type: "date" },
          { name: "结束日期", field_type: "date" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const schemaVer = tblJson.table.schema_version as number;
    const fields = tblJson.table.fields as ApiFieldDef[];
    expect(fields.length).toBe(3);

    const fTitle = fields[0]!.field_uid;
    const fStart = fields[1]!.field_uid;
    const fEnd = fields[2]!.field_uid;

    // Seed 3 records: R1 (10th-12th), R2 (unscheduled), R3 (single-day 15th)
    const batchResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/batch`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          expected_schema_version: schemaVer,
          items: [
            {
              op: "create",
              values: {
                [fTitle]: "Release R1",
                [fStart]: d10,
                [fEnd]: d12,
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "Backlog R2",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "Hotfix R3",
                [fStart]: d15,
              },
            },
          ],
        },
      },
    );
    expect(batchResp.status()).toBe(200);
    const createdRecs = (await batchResp.json()).batch.created as ApiRecordItem[];
    expect(createdRecs.length).toBe(3);

    const r1 = createdRecs[0]!.record_uid;
    const r2 = createdRecs[1]!.record_uid;
    const r3 = createdRecs[2]!.record_uid;

    // Login Member B (viewer) on Context B
    const lrB = await pageViewer.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: viewerName, password: "ViewerPassword123!" },
      headers: { origin },
    });
    expect(lrB.status()).toBe(200);
    const csrfB = (await lrB.json()).csrf_token as string;
    await pageViewer.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfB },
      data: { locale: "zh-CN" },
    });

    const tablesUrl = `${BASE}/projects/${puid}/tables`;

    // -------------------------------------------------------------------------
    // Test 1: Single Date & Start/End Range, Month/Week Switch, Unscheduled Drag -> Reschedule -> Grid Parity
    // -------------------------------------------------------------------------
    await pageAdmin.goto(tablesUrl);
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();

    // Create shared calendar view "Release Calendar"
    await pageAdmin.getByTestId("view-create-open-btn").click();
    await pageAdmin.getByTestId("view-create-name-input").fill("Release Calendar");
    await pageAdmin.getByTestId("view-create-type-select").selectOption("calendar");
    await pageAdmin.getByTestId("view-create-scope-select").selectOption("shared");
    const createCalProm = pageAdmin.waitForResponse(
      (res) => res.url().endsWith(`/tables/${tuid}/views`) && res.request().method() === "POST",
    );
    const queryCal1Prom = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/calendar/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-create-submit-btn").click();
    const createCalResp = await createCalProm;
    expect(createCalResp.status()).toBeLessThan(300);
    const calView = (await createCalResp.json()).view as ApiViewSummary;
    const calViewUid = calView.view_uid;
    expect(calView.view_type).toBe("calendar");
    expect((await queryCal1Prom).status()).toBe(200);

    const calTabAdmin = pageAdmin.getByTestId(`view-tab-${calViewUid}`);
    await expect(calTabAdmin).toBeVisible();
    await expect(calTabAdmin).toHaveAttribute("data-view-type", "calendar");
    await expect(calTabAdmin).toHaveAttribute("data-scope", "shared");
    await expect(pageAdmin.getByTestId("table-calendar-view")).toBeVisible();

    // Single-date mode initially: R1 on 10th, R3 on 15th, R2 in unscheduled sidebar
    await expect(pageAdmin.getByTestId("calendar-start-field-select")).toHaveValue(fStart);
    await expect(pageAdmin.getByTestId(`calendar-day-${d10}`).getByTestId(`calendar-event-${r1}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`calendar-day-${d15}`).getByTestId(`calendar-event-${r3}`)).toBeVisible();
    await expect(pageAdmin.getByTestId("calendar-unscheduled-list").getByTestId(`calendar-unscheduled-${r2}`)).toBeVisible();

    // Configure end_date field -> range mode (R1 spans 10th..12th)
    const rangeQueryProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/calendar/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("calendar-end-field-select").selectOption(fEnd);
    expect((await rangeQueryProm).status()).toBe(200);

    await expect(pageAdmin.getByTestId(`calendar-day-${d10}`).getByTestId(`calendar-event-${r1}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`calendar-day-${d12}`).getByTestId(`calendar-event-${r1}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`calendar-day-${d15}`).getByTestId(`calendar-event-${r3}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`calendar-unscheduled-${r2}`)).toBeVisible();

    // Persist start_date & end_date config to the saved calendar view
    const saveCfgProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${calViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-save-config-btn").click();
    expect((await saveCfgProm).status()).toBe(200);

    // Switch Month -> Week -> Month
    const weekQueryProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/calendar/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("calendar-mode-week-btn").click();
    expect((await weekQueryProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId("calendar-mode-week-btn")).toHaveAttribute("aria-pressed", "true");
    await expect(pageAdmin.locator('[data-testid^="calendar-day-"]')).toHaveCount(7);

    const monthQueryProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/calendar/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("calendar-mode-month-btn").click();
    expect((await monthQueryProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId("calendar-mode-month-btn")).toHaveAttribute("aria-pressed", "true");
    const monthDayCount = await pageAdmin.locator('[data-testid^="calendar-day-"]').count();
    expect(monthDayCount).toBeGreaterThanOrEqual(28);

    // Drag unscheduled R2 onto day 18th -> wait for POST .../calendar/reschedule (200)
    const dragReschedProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes("/views/calendar/reschedule") && res.request().method() === "POST",
    );
    const unschedR2 = pageAdmin.getByTestId(`calendar-unscheduled-${r2}`);
    const day18Cell = pageAdmin.getByTestId(`calendar-day-${d18}`);
    await pageAdmin.getByTestId("table-calendar-view").scrollIntoViewIfNeeded();
    await expect(unschedR2).toBeVisible();
    await expect(day18Cell).toBeVisible();
    await unschedR2.dragTo(day18Cell, {
      sourcePosition: { x: 16, y: 12 },
      targetPosition: { x: 24, y: 24 },
    });
    expect((await dragReschedProm).status()).toBe(200);

    // Verify R2 left unscheduled sidebar and appears on 18th
    await expect(pageAdmin.getByTestId(`calendar-unscheduled-${r2}`)).toHaveCount(0);
    await expect(day18Cell.getByTestId(`calendar-event-${r2}`)).toBeVisible();

    // Click R2 event -> open reschedule panel -> reschedule start=20th, end=22nd -> Save
    await day18Cell.getByTestId(`calendar-event-${r2}`).click();
    await expect(pageAdmin.getByTestId("calendar-reschedule-panel")).toBeVisible();
    await pageAdmin.getByTestId("calendar-reschedule-start-input").fill(d20);
    await pageAdmin.getByTestId("calendar-reschedule-end-input").fill(d22);
    const panelReschedProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes("/views/calendar/reschedule") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("calendar-reschedule-save-btn").click();
    expect((await panelReschedProm).status()).toBe(200);

    await expect(pageAdmin.getByTestId("calendar-reschedule-panel")).toHaveCount(0);
    await expect(pageAdmin.getByTestId(`calendar-day-${d18}`).getByTestId(`calendar-event-${r2}`)).toHaveCount(0);
    await expect(pageAdmin.getByTestId(`calendar-day-${d20}`).getByTestId(`calendar-event-${r2}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`calendar-day-${d22}`).getByTestId(`calendar-event-${r2}`)).toBeVisible();

    // Verify Open Detail button works from reschedule panel
    await pageAdmin.getByTestId(`calendar-day-${d20}`).getByTestId(`calendar-event-${r2}`).click();
    await expect(pageAdmin.getByTestId("calendar-reschedule-panel")).toBeVisible();
    await pageAdmin.getByTestId("calendar-open-detail-btn").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toHaveCount(0);

    // Switch back to Grid (view-tab-all) -> verify exact YYYY-MM-DD with zero timezone drift
    await pageAdmin.getByTestId("view-tab-all").click();
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageAdmin.getByTestId(`grid-cell-${r2}-${fStart}`)).toContainText(d20);
    await expect(pageAdmin.getByTestId(`grid-cell-${r2}-${fEnd}`)).toContainText(d22);
    await expect(pageAdmin.getByTestId(`grid-cell-${r1}-${fStart}`)).toContainText(d10);
    await expect(pageAdmin.getByTestId(`grid-cell-${r1}-${fEnd}`)).toContainText(d12);
    await expect(pageAdmin.getByTestId(`grid-cell-${r3}-${fStart}`)).toContainText(d15);

    const recsAfterResched = await fetchAllRecordsMap(pageAdmin, puid, tuid);
    const r2After = recsAfterResched.get(r2)!;
    expect(r2After.values[fStart]).toBe(d20);
    expect(r2After.values[fEnd]).toBe(d22);
    expect(recsAfterResched.get(r1)!.version).toBe(1);
    expect(recsAfterResched.get(r3)!.version).toBe(1);

    // -------------------------------------------------------------------------
    // Test 2: end_date < start_date Strictly Rejected (UI + API 400)
    // -------------------------------------------------------------------------
    await calTabAdmin.click();
    await expect(pageAdmin.getByTestId("table-calendar-view")).toBeVisible();

    await pageAdmin.getByTestId(`calendar-day-${d20}`).getByTestId(`calendar-event-${r2}`).click();
    await expect(pageAdmin.getByTestId("calendar-reschedule-panel")).toBeVisible();
    await pageAdmin.getByTestId("calendar-reschedule-start-input").fill(d22);
    await pageAdmin.getByTestId("calendar-reschedule-end-input").fill(d19);
    await pageAdmin.getByTestId("calendar-reschedule-save-btn").click();

    await expect(pageAdmin.getByTestId("calendar-error")).toBeVisible();

    // Verify via API that R2 still has d20 / d22 unchanged
    const recsAfterInvalidUi = await fetchAllRecordsMap(pageAdmin, puid, tuid);
    expect(recsAfterInvalidUi.get(r2)!.values[fStart]).toBe(d20);
    expect(recsAfterInvalidUi.get(r2)!.values[fEnd]).toBe(d22);
    const r2VersionBeforeApi = recsAfterInvalidUi.get(r2)!.version;

    // Verify direct API POST .../calendar/reschedule with end < start returns 400
    const invalidApiResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/calendar/reschedule`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          record_uid: r2,
          start_field_uid: fStart,
          end_field_uid: fEnd,
          start_date: d22,
          end_date: d19,
          expected_version: r2VersionBeforeApi,
        },
      },
    );
    expect(invalidApiResp.status()).toBe(400);

    const recsAfterInvalidApi = await fetchAllRecordsMap(pageAdmin, puid, tuid);
    expect(recsAfterInvalidApi.get(r2)!.values[fStart]).toBe(d20);
    expect(recsAfterInvalidApi.get(r2)!.values[fEnd]).toBe(d22);

    await pageAdmin.getByTestId("calendar-reschedule-cancel-btn").click();
    await expect(pageAdmin.getByTestId("calendar-reschedule-panel")).toHaveCount(0);

    // -------------------------------------------------------------------------
    // Test 3: T071 Common View Ops Regression + Viewer Readonly
    // -------------------------------------------------------------------------
    // Rename "Release Calendar" -> "Team Schedule"
    await pageAdmin.getByTestId("view-rename-btn").click();
    await pageAdmin.getByTestId("view-rename-input").fill("Team Schedule");
    const renameProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${calViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-rename-confirm-btn").click();
    expect((await renameProm).status()).toBe(200);
    await expect(calTabAdmin).toContainText("Team Schedule");

    // Duplicate & delete duplicate
    const dupProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${calViewUid}/duplicate`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-duplicate-btn").click();
    const dupResp = await dupProm;
    expect(dupResp.status()).toBeLessThan(300);
    const dupView = (await dupResp.json()).view as ApiViewSummary;
    const dupViewUid = dupView.view_uid;
    expect(dupView.view_type).toBe("calendar");
    await expect(pageAdmin.getByTestId(`view-tab-${dupViewUid}`)).toBeVisible();

    const delDupProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${dupViewUid}`) && res.request().method() === "DELETE",
    );
    await pageAdmin.getByTestId("view-delete-btn").click();
    expect((await delDupProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId(`view-tab-${dupViewUid}`)).toHaveCount(0);

    // Select "Team Schedule", favorite & set default
    await calTabAdmin.click();
    await expect(calTabAdmin).toHaveAttribute("aria-selected", "true");

    const favProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${calViewUid}/favorite`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-favorite-btn").click();
    expect((await favProm).status()).toBe(200);
    await expect(calTabAdmin).toHaveAttribute("data-is-favorite", "true");

    const defProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${calViewUid}/default`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-default-btn").click();
    expect((await defProm).status()).toBe(200);
    await expect(calTabAdmin).toHaveAttribute("data-is-default", "true");

    // Reload page -> verify "Team Schedule" persisted as default & favorite with start/end config
    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();
    await expect(calTabAdmin).toHaveAttribute("aria-selected", "true");
    await expect(calTabAdmin).toHaveAttribute("data-is-default", "true");
    await expect(calTabAdmin).toHaveAttribute("data-is-favorite", "true");
    await expect(pageAdmin.getByTestId("table-calendar-view")).toBeVisible();
    await expect(pageAdmin.getByTestId("calendar-start-field-select")).toHaveValue(fStart);
    await expect(pageAdmin.getByTestId("calendar-end-field-select")).toHaveValue(fEnd);
    await expect(pageAdmin.getByTestId(`calendar-day-${d20}`).getByTestId(`calendar-event-${r2}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`calendar-day-${d22}`).getByTestId(`calendar-event-${r2}`)).toBeVisible();

    // Viewer logs in on Context B -> readonly protection
    await pageViewer.goto(tablesUrl);
    await expect(pageViewer.getByTestId("saved-views-bar")).toBeVisible();
    const calTabViewer = pageViewer.getByTestId(`view-tab-${calViewUid}`);
    await expect(calTabViewer).toBeVisible();
    await calTabViewer.click();
    await expect(pageViewer.getByTestId("table-calendar-view")).toBeVisible();

    await expect(pageViewer.getByTestId("calendar-readonly-notice")).toBeVisible();
    const viewerEventR1 = pageViewer
      .getByTestId(`calendar-day-${d10}`)
      .getByTestId(`calendar-event-${r1}`);
    await expect(viewerEventR1).toBeVisible();
    await expect(viewerEventR1).toHaveAttribute("draggable", "false");
    await expect(viewerEventR1).toHaveAttribute("data-can-reschedule", "false");

    await viewerEventR1.click();
    await expect(pageViewer.getByTestId("calendar-reschedule-panel")).toBeVisible();
    await expect(pageViewer.getByTestId("calendar-reschedule-save-btn")).toBeDisabled();
    await pageViewer.getByTestId("calendar-reschedule-cancel-btn").click();

    await expect(pageViewer.getByTestId("view-save-config-btn")).toBeDisabled();
    await expect(pageViewer.getByTestId("view-rename-btn")).toBeDisabled();
    await expect(pageViewer.getByTestId("view-delete-btn")).toBeDisabled();

    // Direct API reschedule returns 403 for Viewer
    const viewerReschedResp = await pageViewer.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/calendar/reschedule`,
      {
        headers: { origin, "x-csrf-token": csrfB },
        data: {
          record_uid: r1,
          start_field_uid: fStart,
          end_field_uid: fEnd,
          start_date: d15,
          end_date: d18,
          expected_version: 1,
        },
      },
    );
    expect(viewerReschedResp.status()).toBe(403);

    // -------------------------------------------------------------------------
    // Test 4: Bilingual Switch (zh-CN <-> en) & Axe-Core 0 Violations
    // -------------------------------------------------------------------------
    await runAxe(pageAdmin);
    await runAxe(pageViewer);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");
    await expect(pageAdmin.getByTestId("table-calendar-view")).toContainText("Start date field");
    await expect(pageAdmin.getByTestId("calendar-mode-month-btn")).toContainText("Month");
    await expect(pageAdmin.getByTestId("calendar-mode-week-btn")).toContainText("Week");
    await runAxe(pageAdmin);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "简体中文" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(pageAdmin.getByTestId("table-calendar-view")).toContainText("开始日期字段");
    await expect(pageAdmin.getByTestId("calendar-mode-month-btn")).toContainText("月视图");
    await expect(pageAdmin.getByTestId("calendar-mode-week-btn")).toContainText("周视图");
    await runAxe(pageAdmin);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
