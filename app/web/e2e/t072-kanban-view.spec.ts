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
  config?: {
    options?: Array<{ id: string; label: string }>;
  };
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

test.describe("T072 Structured Table Kanban View & T071 View Ops Regression", () => {
  test("verifies kanban creation, drag write-back with single-record grid sync, group-by switching, common view ops regression, viewer readonly protection, bilingual UI & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 860 } });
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
          team_name: "Nookrel T072 Team",
          admin_username: "admin72",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin72", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const viewerName = `viewer_b_${suf}`;
    const uBResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: viewerName,
        password: "ViewerPassword123!",
        display_name: "Member B Viewer",
      },
    });
    expect(uBResp.status()).toBe(201);
    const viewerUid = (await uBResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T072 看板视图项目-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const addBResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(addBResp.status()).toBe(200);

    // Table with title, status (todo/doing/done), priority (high/low single_select), note
    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: `T072 迭代看板表-${suf}`,
        fields: [
          { name: "标题", field_type: "text", is_primary: true },
          {
            name: "状态",
            field_type: "status",
            config: {
              options: [
                { id: "todo", label: "todo", order: 0 },
                { id: "doing", label: "doing", order: 1 },
                { id: "done", label: "done", order: 2 },
              ],
            },
          },
          {
            name: "优先级",
            field_type: "single_select",
            config: {
              options: [
                { id: "high", label: "high", order: 0 },
                { id: "low", label: "low", order: 1 },
              ],
            },
          },
          { name: "备注", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const schemaVer = tblJson.table.schema_version as number;
    const fields = tblJson.table.fields as ApiFieldDef[];
    expect(fields.length).toBe(4);

    const fTitle = fields[0]!.field_uid;
    const fStatus = fields[1]!.field_uid;
    const fPriority = fields[2]!.field_uid;
    const fNote = fields[3]!.field_uid;

    const statusOpts = fields[1]!.config?.options ?? [];
    const priorityOpts = fields[2]!.config?.options ?? [];
    const optTodo = statusOpts.find((o) => o.label === "todo")!.id;
    const optDoing = statusOpts.find((o) => o.label === "doing")!.id;
    const optDone = statusOpts.find((o) => o.label === "done")!.id;
    const optHigh = priorityOpts.find((o) => o.label === "high")!.id;
    const optLow = priorityOpts.find((o) => o.label === "low")!.id;

    // Seed 3 records: R1=todo/high, R2=todo/low, R3=done/high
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
                [fTitle]: "Task R1",
                [fStatus]: optTodo,
                [fPriority]: optHigh,
                [fNote]: "Alpha note",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "Task R2",
                [fStatus]: optTodo,
                [fPriority]: optLow,
                [fNote]: "Beta note",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "Task R3",
                [fStatus]: optDone,
                [fPriority]: optHigh,
                [fNote]: "Gamma note",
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
    // Test 1: Kanban Creation & Drag Write-Back -> Grid Single-Record Sync
    // -------------------------------------------------------------------------
    await pageAdmin.goto(tablesUrl);
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();

    // Admin creates a shared kanban view "Sprint Board" via SavedViewsBar
    await pageAdmin.getByTestId("view-create-open-btn").click();
    await pageAdmin.getByTestId("view-create-name-input").fill("Sprint Board");
    await pageAdmin.getByTestId("view-create-type-select").selectOption("kanban");
    await pageAdmin.getByTestId("view-create-scope-select").selectOption("shared");
    const createKanbanProm = pageAdmin.waitForResponse(
      (res) => res.url().endsWith(`/tables/${tuid}/views`) && res.request().method() === "POST",
    );
    const queryKanban1Prom = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/kanban/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-create-submit-btn").click();
    const createKanbanResp = await createKanbanProm;
    expect(createKanbanResp.status()).toBeLessThan(300);
    const kanbanView = (await createKanbanResp.json()).view as ApiViewSummary;
    const kanbanViewUid = kanbanView.view_uid;
    expect(kanbanView.view_type).toBe("kanban");
    expect((await queryKanban1Prom).status()).toBe(200);

    const kanbanTabAdmin = pageAdmin.getByTestId(`view-tab-${kanbanViewUid}`);
    await expect(kanbanTabAdmin).toBeVisible();
    await expect(kanbanTabAdmin).toHaveAttribute("data-view-type", "kanban");
    await expect(kanbanTabAdmin).toHaveAttribute("data-scope", "shared");
    await expect(pageAdmin.getByTestId("table-kanban-view")).toBeVisible();

    // Verify R1 & R2 in todo column and R3 in done column
    const colTodo = pageAdmin.getByTestId(`kanban-col-${optTodo}`);
    const colDoing = pageAdmin.getByTestId(`kanban-col-${optDoing}`);
    const colDone = pageAdmin.getByTestId(`kanban-col-${optDone}`);

    await expect(colTodo.getByTestId(`kanban-card-${r1}`)).toBeVisible();
    await expect(colTodo.getByTestId(`kanban-card-${r2}`)).toBeVisible();
    await expect(colDone.getByTestId(`kanban-card-${r3}`)).toBeVisible();
    await expect(colDoing.getByTestId(`kanban-card-${r1}`)).toHaveCount(0);
    await expect(pageAdmin.getByTestId(`kanban-card-${r1}`)).toHaveAttribute("draggable", "true");
    await expect(pageAdmin.getByTestId(`kanban-card-${r1}`)).toHaveAttribute(
      "data-can-drag",
      "true",
    );
    await expect(pageAdmin.getByTestId(`kanban-card-move-${r1}`)).toBeVisible();

    // Drag R1 card onto doing column -> wait for POST .../kanban/move (200) -> verify R1 moved
    const moveProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/kanban/move") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId(`kanban-card-${r1}`).dragTo(colDoing, {
      sourcePosition: { x: 12, y: 12 },
      targetPosition: { x: 40, y: 60 },
    });
    const moveResp = await moveProm;
    expect(moveResp.status()).toBe(200);

    await expect(colDoing.getByTestId(`kanban-card-${r1}`)).toBeVisible();
    await expect(colTodo.getByTestId(`kanban-card-${r1}`)).toHaveCount(0);
    await expect(colTodo.getByTestId(`kanban-card-${r2}`)).toBeVisible();
    await expect(colDone.getByTestId(`kanban-card-${r3}`)).toBeVisible();

    // Clicking card title opens RecordDetailDrawer
    await pageAdmin.getByTestId(`kanban-card-title-${r1}`).click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId("record-detail-version")).toContainText("v2");
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toHaveCount(0);

    // Switch back to Grid (view-tab-all) -> verify ONLY R1 changed to doing (v2), R2 & R3 unchanged (v1)
    await pageAdmin.getByTestId("view-tab-all").click();
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageAdmin.getByTestId(`grid-cell-${r1}-${fStatus}`)).toContainText("doing");
    await expect(pageAdmin.getByTestId(`grid-cell-${r2}-${fStatus}`)).toContainText("todo");
    await expect(pageAdmin.getByTestId(`grid-cell-${r3}-${fStatus}`)).toContainText("done");

    const recsAfterDrag = await fetchAllRecordsMap(pageAdmin, puid, tuid);
    const rec1 = recsAfterDrag.get(r1)!;
    const rec2 = recsAfterDrag.get(r2)!;
    const rec3 = recsAfterDrag.get(r3)!;
    expect(rec1.values[fStatus]).toBe(optDoing);
    expect(rec1.version).toBe(2);
    expect(rec1.values[fNote]).toBe("Alpha note");
    expect(rec2.values[fStatus]).toBe(optTodo);
    expect(rec2.version).toBe(1);
    expect(rec2.values[fNote]).toBe("Beta note");
    expect(rec3.values[fStatus]).toBe(optDone);
    expect(rec3.version).toBe(1);
    expect(rec3.values[fNote]).toBe("Gamma note");

    // Switch back to "Sprint Board", switch group-by field to priority (single_select), verify regroup, save config
    await kanbanTabAdmin.click();
    await expect(pageAdmin.getByTestId("table-kanban-view")).toBeVisible();

    const priorityQueryProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/kanban/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("kanban-groupby-select").selectOption(fPriority);
    expect((await priorityQueryProm).status()).toBe(200);

    const colHigh = pageAdmin.getByTestId(`kanban-col-${optHigh}`);
    const colLow = pageAdmin.getByTestId(`kanban-col-${optLow}`);
    await expect(colHigh.getByTestId(`kanban-card-${r1}`)).toBeVisible();
    await expect(colHigh.getByTestId(`kanban-card-${r3}`)).toBeVisible();
    await expect(colLow.getByTestId(`kanban-card-${r2}`)).toBeVisible();

    const saveConfigProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${kanbanViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-save-config-btn").click();
    expect((await saveConfigProm).status()).toBe(200);

    // -------------------------------------------------------------------------
    // Test 2: T071 Common View Ops Regression on Kanban View
    // -------------------------------------------------------------------------
    // Rename "Sprint Board" -> "Kanban Main"
    await pageAdmin.getByTestId("view-rename-btn").click();
    await pageAdmin.getByTestId("view-rename-input").fill("Kanban Main");
    const renameProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${kanbanViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-rename-confirm-btn").click();
    expect((await renameProm).status()).toBe(200);
    await expect(kanbanTabAdmin).toContainText("Kanban Main");

    // Duplicate "Kanban Main"
    const dupProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${kanbanViewUid}/duplicate`) &&
        res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-duplicate-btn").click();
    const dupResp = await dupProm;
    expect(dupResp.status()).toBeLessThan(300);
    const dupView = (await dupResp.json()).view as ApiViewSummary;
    const dupViewUid = dupView.view_uid;
    expect(dupView.view_type).toBe("kanban");
    await expect(pageAdmin.getByTestId(`view-tab-${dupViewUid}`)).toBeVisible();

    // Delete duplicate
    const delDupProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${dupViewUid}`) && res.request().method() === "DELETE",
    );
    await pageAdmin.getByTestId("view-delete-btn").click();
    expect((await delDupProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId(`view-tab-${dupViewUid}`)).toHaveCount(0);

    // Select "Kanban Main", toggle favorite & set default
    await kanbanTabAdmin.click();
    await expect(kanbanTabAdmin).toHaveAttribute("aria-selected", "true");

    const favProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${kanbanViewUid}/favorite`) &&
        res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-favorite-btn").click();
    expect((await favProm).status()).toBe(200);
    await expect(kanbanTabAdmin).toHaveAttribute("data-is-favorite", "true");

    const defProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${kanbanViewUid}/default`) &&
        res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-default-btn").click();
    expect((await defProm).status()).toBe(200);
    await expect(kanbanTabAdmin).toHaveAttribute("data-is-default", "true");

    // Reload page -> verify "Kanban Main" auto-loads as default Kanban view with favorite badge & persisted group_by
    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();
    await expect(kanbanTabAdmin).toHaveAttribute("aria-selected", "true");
    await expect(kanbanTabAdmin).toHaveAttribute("data-is-default", "true");
    await expect(kanbanTabAdmin).toHaveAttribute("data-is-favorite", "true");
    await expect(pageAdmin.getByTestId("table-kanban-view")).toBeVisible();
    await expect(pageAdmin.getByTestId("kanban-groupby-select")).toHaveValue(fPriority);
    await expect(pageAdmin.getByTestId(`kanban-col-${optHigh}`).getByTestId(`kanban-card-${r1}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`kanban-col-${optHigh}`).getByTestId(`kanban-card-${r3}`)).toBeVisible();
    await expect(pageAdmin.getByTestId(`kanban-col-${optLow}`).getByTestId(`kanban-card-${r2}`)).toBeVisible();

    // -------------------------------------------------------------------------
    // Test 3: Viewer Readonly Drag Disabled + Shared View Protection
    // -------------------------------------------------------------------------
    await pageViewer.goto(tablesUrl);
    await expect(pageViewer.getByTestId("saved-views-bar")).toBeVisible();
    const kanbanTabViewer = pageViewer.getByTestId(`view-tab-${kanbanViewUid}`);
    await expect(kanbanTabViewer).toBeVisible();
    await kanbanTabViewer.click();
    await expect(pageViewer.getByTestId("table-kanban-view")).toBeVisible();

    // Readonly notice visible, drag disabled, quick-move absent, shared view edit actions disabled
    await expect(pageViewer.getByTestId("kanban-readonly-notice")).toBeVisible();
    const viewerCardR1 = pageViewer.getByTestId(`kanban-card-${r1}`);
    await expect(viewerCardR1).toBeVisible();
    await expect(viewerCardR1).toHaveAttribute("draggable", "false");
    await expect(viewerCardR1).toHaveAttribute("data-can-drag", "false");
    await expect(pageViewer.getByTestId(`kanban-card-move-${r1}`)).toHaveCount(0);

    await expect(pageViewer.getByTestId("view-save-config-btn")).toBeDisabled();
    await expect(pageViewer.getByTestId("view-rename-btn")).toBeDisabled();
    await expect(pageViewer.getByTestId("view-delete-btn")).toBeDisabled();

    // Direct API POST .../kanban/move returns 403 for Viewer
    const viewerMoveResp = await pageViewer.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/kanban/move`,
      {
        headers: { origin, "x-csrf-token": csrfB },
        data: {
          record_uid: r1,
          group_by_field_uid: fPriority,
          target_option: optLow,
          expected_version: 2,
        },
      },
    );
    expect(viewerMoveResp.status()).toBe(403);

    // -------------------------------------------------------------------------
    // Test 4: Bilingual Switch (zh-CN <-> en) & Axe-Core 0 Violations
    // -------------------------------------------------------------------------
    await runAxe(pageAdmin);
    await runAxe(pageViewer);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");
    await expect(pageAdmin.getByTestId("table-kanban-view")).toContainText("Group columns by");
    await expect(pageAdmin.getByTestId("view-save-config-btn")).toContainText("Save View");
    await runAxe(pageAdmin);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "简体中文" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(pageAdmin.getByTestId("table-kanban-view")).toContainText("分列字段");
    await expect(pageAdmin.getByTestId("view-save-config-btn")).toContainText("保存视图");
    await runAxe(pageAdmin);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
