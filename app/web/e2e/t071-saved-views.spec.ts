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

async function getVisibleGridRowUids(page: import("@playwright/test").Page): Promise<string[]> {
  return page.locator(".nk-grid-body-row").evaluateAll((els) => {
    return els
      .map((el) => ({
        uid: (el.getAttribute("data-testid") ?? "").replace(/^grid-row-/, ""),
        rowIdx: Number(el.getAttribute("aria-rowindex") ?? "0"),
      }))
      .filter((x) => x.uid.length > 0)
      .sort((a, b) => a.rowIdx - b.rowIdx)
      .map((x) => x.uid);
  });
}

test.describe("T071 Personal & Shared Saved Views Lifecycle", () => {
  test("verifies shared view lifecycle, dual-member personal filter isolation, unauthorized shared view protection, per-user favorites, bilingual UI & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const ctxMemberA = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const ctxMemberB = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageA = await ctxMemberA.newPage();
    const pageB = await ctxMemberB.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin (owner), Member A (editor), Member B (viewer), Project, Table & 4 Records
    // -------------------------------------------------------------------------
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T071 Team",
          admin_username: "admin71",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin71", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const userAName = `member_a_${suf}`;
    const userBName = `member_b_${suf}`;

    const uAResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: userAName,
        password: "EditorPassword123!",
        display_name: "Member A Editor",
      },
    });
    expect(uAResp.status()).toBe(201);
    const memberAUid = (await uAResp.json()).user_uid as string;

    const uBResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: userBName,
        password: "ViewerPassword123!",
        display_name: "Member B Viewer",
      },
    });
    expect(uBResp.status()).toBe(201);
    const memberBUid = (await uBResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T071 视图生命周期项目-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const addAResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: memberAUid, role: "editor" },
    });
    expect(addAResp.status()).toBe(200);

    const addBResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: memberBUid, role: "viewer" },
    });
    expect(addBResp.status()).toBe(200);

    // Seed table with title, region (East/West), status (todo/done)
    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: `T071 区域任务表-${suf}`,
        fields: [
          { name: "标题", field_type: "text", is_primary: true },
          {
            name: "区域",
            field_type: "single_select",
            config: {
              options: [
                { id: "", label: "East", order: 0 },
                { id: "", label: "West", order: 1 },
              ],
            },
          },
          {
            name: "状态",
            field_type: "status",
            config: {
              options: [
                { id: "", label: "todo", order: 0 },
                { id: "", label: "done", order: 1 },
              ],
            },
          },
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
    const fRegion = fields[1]!.field_uid;
    const fStatus = fields[2]!.field_uid;

    const regionOpts = fields[1]!.config?.options ?? [];
    const statusOpts = fields[2]!.config?.options ?? [];
    const optEast = regionOpts.find((o) => o.label === "East")!.id;
    const optWest = regionOpts.find((o) => o.label === "West")!.id;
    const optTodo = statusOpts.find((o) => o.label === "todo")!.id;
    const optDone = statusOpts.find((o) => o.label === "done")!.id;

    // 4 records: 2 East (E1 todo, E2 done), 2 West (W1 todo, W2 done)
    const seedRows = [
      { key: "E1", title: "East-Todo", region: optEast, status: optTodo },
      { key: "E2", title: "East-Done", region: optEast, status: optDone },
      { key: "W1", title: "West-Todo", region: optWest, status: optTodo },
      { key: "W2", title: "West-Done", region: optWest, status: optDone },
    ];
    const batchResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/batch`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          expected_schema_version: schemaVer,
          items: seedRows.map((r) => ({
            op: "create",
            values: { [fTitle]: r.title, [fRegion]: r.region, [fStatus]: r.status },
          })),
        },
      },
    );
    expect(batchResp.status()).toBe(200);
    const createdRecs = (await batchResp.json()).batch.created as ApiRecordItem[];
    expect(createdRecs.length).toBe(4);

    const uidByKey = new Map<string, string>();
    for (let i = 0; i < seedRows.length; i += 1) {
      uidByKey.set(seedRows[i]!.key, createdRecs[i]!.record_uid);
    }
    const eastUids = [uidByKey.get("E1")!, uidByKey.get("E2")!].sort();
    const westUids = [uidByKey.get("W1")!, uidByKey.get("W2")!].sort();
    const doneUids = [uidByKey.get("E2")!, uidByKey.get("W2")!].sort();

    // Login Member A (editor) and Member B (viewer) on separate browser contexts
    const lrA = await pageA.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: userAName, password: "EditorPassword123!" },
      headers: { origin },
    });
    expect(lrA.status()).toBe(200);
    const csrfA = (await lrA.json()).csrf_token as string;
    await pageA.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfA },
      data: { locale: "zh-CN" },
    });

    const lrB = await pageB.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: userBName, password: "ViewerPassword123!" },
      headers: { origin },
    });
    expect(lrB.status()).toBe(200);
    const csrfB = (await lrB.json()).csrf_token as string;
    await pageB.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfB },
      data: { locale: "zh-CN" },
    });

    const tablesUrl = `${BASE}/projects/${puid}/tables`;

    // -------------------------------------------------------------------------
    // Test 1: Admin Shared View Lifecycle
    // -------------------------------------------------------------------------
    await pageAdmin.goto(tablesUrl);
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();
    await expect.poll(() => getVisibleGridRowUids(pageAdmin)).toHaveLength(4);

    // Apply filter region == East
    await pageAdmin.getByTestId("toggle-filter-panel").click();
    await pageAdmin.getByTestId("filter-add-cond-root").click();
    await pageAdmin.getByTestId("filter-cond-field-0").selectOption(fRegion);
    await pageAdmin.getByTestId("filter-cond-op-0").selectOption("eq");
    await pageAdmin.getByTestId("filter-cond-value-0").selectOption(optEast);
    const qAdm1 = pageAdmin.waitForResponse(
      (res) => res.url().includes("/records/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("query-apply-btn").click();
    expect((await qAdm1).status()).toBe(200);
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageAdmin)).sort())
      .toEqual(eastUids);

    // Create shared view "East Shared"
    await pageAdmin.getByTestId("view-create-open-btn").click();
    await expect(pageAdmin.getByTestId("view-create-scope-select").locator('option[value="shared"]')).toHaveCount(1);
    await pageAdmin.getByTestId("view-create-name-input").fill("East Shared");
    await pageAdmin.getByTestId("view-create-scope-select").selectOption("shared");
    const createSharedProm = pageAdmin.waitForResponse(
      (res) => res.url().endsWith(`/tables/${tuid}/views`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-create-submit-btn").click();
    const createSharedResp = await createSharedProm;
    expect(createSharedResp.status()).toBeLessThan(300);
    const sharedView = (await createSharedResp.json()).view as ApiViewSummary;
    const sharedViewUid = sharedView.view_uid;
    expect(sharedViewUid).toBeTruthy();

    const sharedTabAdmin = pageAdmin.getByTestId(`view-tab-${sharedViewUid}`);
    await expect(sharedTabAdmin).toBeVisible();
    await expect(sharedTabAdmin).toHaveAttribute("data-scope", "shared");
    await expect(sharedTabAdmin).toHaveAttribute("data-view-type", "grid");

    // Save config explicitly
    const saveSharedProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${sharedViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-save-config-btn").click();
    expect((await saveSharedProm).status()).toBe(200);

    // Rename "East Shared" -> "East Team View"
    await pageAdmin.getByTestId("view-rename-btn").click();
    await pageAdmin.getByTestId("view-rename-input").fill("East Team View");
    const renameSharedProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${sharedViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-rename-confirm-btn").click();
    expect((await renameSharedProm).status()).toBe(200);
    await expect(sharedTabAdmin).toContainText("East Team View");

    // Duplicate "East Team View"
    const dupSharedProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${sharedViewUid}/duplicate`) &&
        res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-duplicate-btn").click();
    const dupSharedResp = await dupSharedProm;
    expect(dupSharedResp.status()).toBeLessThan(300);
    const dupViewUid = ((await dupSharedResp.json()).view as ApiViewSummary).view_uid;
    await expect(pageAdmin.getByTestId(`view-tab-${dupViewUid}`)).toBeVisible();

    // Delete the duplicate to also exercise delete lifecycle cleanly
    const delDupProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${dupViewUid}`) && res.request().method() === "DELETE",
    );
    await pageAdmin.getByTestId("view-delete-btn").click();
    expect((await delDupProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId(`view-tab-${dupViewUid}`)).toHaveCount(0);

    // Select "East Team View", toggle favorite & set as default
    await sharedTabAdmin.click();
    await expect(sharedTabAdmin).toHaveAttribute("aria-selected", "true");

    const favAdmProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${sharedViewUid}/favorite`) &&
        res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-favorite-btn").click();
    expect((await favAdmProm).status()).toBe(200);
    await expect(sharedTabAdmin).toHaveAttribute("data-is-favorite", "true");

    const defAdmProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${sharedViewUid}/default`) &&
        res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-default-btn").click();
    expect((await defAdmProm).status()).toBe(200);
    await expect(sharedTabAdmin).toHaveAttribute("data-is-default", "true");

    // Reload Admin page -> "East Team View" auto-loads as default with favorite badge & East filter!
    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();
    await expect(sharedTabAdmin).toHaveAttribute("aria-selected", "true");
    await expect(sharedTabAdmin).toHaveAttribute("data-is-default", "true");
    await expect(sharedTabAdmin).toHaveAttribute("data-is-favorite", "true");
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageAdmin)).sort())
      .toEqual(eastUids);

    // -------------------------------------------------------------------------
    // Test 2: Dual-Member Personal Filter Isolation
    // -------------------------------------------------------------------------
    await pageA.goto(tablesUrl);
    await expect(pageA.getByTestId("saved-views-bar")).toBeVisible();
    await expect(pageA.getByTestId(`view-tab-${sharedViewUid}`)).toBeVisible();

    // Reset to All Records first, then filter region == West and create personal view "A-West-Only"
    await pageA.getByTestId("view-tab-all").click();
    await expect.poll(() => getVisibleGridRowUids(pageA)).toHaveLength(4);

    await pageA.getByTestId("toggle-filter-panel").click();
    await pageA.getByTestId("filter-add-cond-root").click();
    await pageA.getByTestId("filter-cond-field-0").selectOption(fRegion);
    await pageA.getByTestId("filter-cond-op-0").selectOption("eq");
    await pageA.getByTestId("filter-cond-value-0").selectOption(optWest);
    const qA1 = pageA.waitForResponse(
      (res) => res.url().includes("/records/query") && res.request().method() === "POST",
    );
    await pageA.getByTestId("query-apply-btn").click();
    expect((await qA1).status()).toBe(200);
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageA)).sort())
      .toEqual(westUids);

    await pageA.getByTestId("view-create-open-btn").click();
    // Non-admin editor MUST NOT see shared scope option in create select
    await expect(
      pageA.getByTestId("view-create-scope-select").locator('option[value="shared"]'),
    ).toHaveCount(0);
    await pageA.getByTestId("view-create-name-input").fill("A-West-Only");
    const createAProm = pageA.waitForResponse(
      (res) => res.url().endsWith(`/tables/${tuid}/views`) && res.request().method() === "POST",
    );
    await pageA.getByTestId("view-create-submit-btn").click();
    const createAResp = await createAProm;
    expect(createAResp.status()).toBeLessThan(300);
    const viewAUid = ((await createAResp.json()).view as ApiViewSummary).view_uid;
    await expect(pageA.getByTestId(`view-tab-${viewAUid}`)).toHaveAttribute("data-scope", "personal");

    const saveAProm = pageA.waitForResponse(
      (res) => res.url().includes(`/views/${viewAUid}`) && res.request().method() === "PATCH",
    );
    await pageA.getByTestId("view-save-config-btn").click();
    expect((await saveAProm).status()).toBe(200);
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageA)).sort())
      .toEqual(westUids);

    // Member B (viewer) logs in on Context B -> does NOT see "A-West-Only"
    await pageB.goto(tablesUrl);
    await expect(pageB.getByTestId("saved-views-bar")).toBeVisible();
    await expect(pageB.getByTestId(`view-tab-${viewAUid}`)).toHaveCount(0);
    await expect(pageB.getByTestId("saved-views-bar")).not.toContainText("A-West-Only");

    // Member B creates personal view "B-East-Only" with region == East
    await pageB.getByTestId("view-tab-all").click();
    await expect.poll(() => getVisibleGridRowUids(pageB)).toHaveLength(4);

    await pageB.getByTestId("toggle-filter-panel").click();
    await pageB.getByTestId("filter-add-cond-root").click();
    await pageB.getByTestId("filter-cond-field-0").selectOption(fRegion);
    await pageB.getByTestId("filter-cond-op-0").selectOption("eq");
    await pageB.getByTestId("filter-cond-value-0").selectOption(optEast);
    const qB1 = pageB.waitForResponse(
      (res) => res.url().includes("/records/query") && res.request().method() === "POST",
    );
    await pageB.getByTestId("query-apply-btn").click();
    expect((await qB1).status()).toBe(200);
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageB)).sort())
      .toEqual(eastUids);

    await pageB.getByTestId("view-create-open-btn").click();
    // Viewer MUST NOT see shared scope option in create select
    await expect(
      pageB.getByTestId("view-create-scope-select").locator('option[value="shared"]'),
    ).toHaveCount(0);
    await pageB.getByTestId("view-create-name-input").fill("B-East-Only");
    const createBProm = pageB.waitForResponse(
      (res) => res.url().endsWith(`/tables/${tuid}/views`) && res.request().method() === "POST",
    );
    await pageB.getByTestId("view-create-submit-btn").click();
    const createBResp = await createBProm;
    expect(createBResp.status()).toBeLessThan(300);
    const viewBUid = ((await createBResp.json()).view as ApiViewSummary).view_uid;
    await expect(pageB.getByTestId(`view-tab-${viewBUid}`)).toHaveAttribute("data-scope", "personal");

    const saveBProm = pageB.waitForResponse(
      (res) => res.url().includes(`/views/${viewBUid}`) && res.request().method() === "PATCH",
    );
    await pageB.getByTestId("view-save-config-btn").click();
    expect((await saveBProm).status()).toBe(200);
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageB)).sort())
      .toEqual(eastUids);

    // Member A updates "A-West-Only" filter to status == done and saves
    await pageA.getByTestId("filter-cond-field-0").selectOption(fStatus);
    await pageA.getByTestId("filter-cond-op-0").selectOption("eq");
    await pageA.getByTestId("filter-cond-value-0").selectOption(optDone);
    const qA2 = pageA.waitForResponse(
      (res) => res.url().includes("/records/query") && res.request().method() === "POST",
    );
    await pageA.getByTestId("query-apply-btn").click();
    expect((await qA2).status()).toBe(200);
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageA)).sort())
      .toEqual(doneUids);

    const saveA2Prom = pageA.waitForResponse(
      (res) => res.url().includes(`/views/${viewAUid}`) && res.request().method() === "PATCH",
    );
    await pageA.getByTestId("view-save-config-btn").click();
    expect((await saveA2Prom).status()).toBe(200);

    // Reload Context B -> Member B's "B-East-Only" is 100% unaffected (still shows the 2 East rows)!
    await pageB.reload();
    await expect(pageB.getByTestId("saved-views-bar")).toBeVisible();
    await expect(pageB.getByTestId(`view-tab-${viewAUid}`)).toHaveCount(0);
    const qBReload = pageB.waitForResponse(
      (res) => res.url().includes("/records/query") && res.request().method() === "POST",
    );
    await pageB.getByTestId(`view-tab-${viewBUid}`).click();
    expect((await qBReload).status()).toBe(200);
    await expect
      .poll(async () => (await getVisibleGridRowUids(pageB)).sort())
      .toEqual(eastUids);

    // -------------------------------------------------------------------------
    // Test 3: Unauthorized Shared View Protection & Per-User Favorite Isolation
    // -------------------------------------------------------------------------
    // Member B (viewer) selects "East Team View" -> Save/Rename/Delete disabled + API 403
    const sharedTabB = pageB.getByTestId(`view-tab-${sharedViewUid}`);
    await sharedTabB.click();
    await expect(sharedTabB).toHaveAttribute("aria-selected", "true");
    await expect(pageB.getByTestId("view-save-config-btn")).toBeDisabled();
    await expect(pageB.getByTestId("view-rename-btn")).toBeDisabled();
    await expect(pageB.getByTestId("view-delete-btn")).toBeDisabled();

    const patchBResp = await pageB.request.patch(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/${sharedViewUid}`,
      {
        headers: { origin, "x-csrf-token": csrfB },
        data: { name: "Hijacked By Viewer" },
      },
    );
    expect(patchBResp.status()).toBe(403);

    const delBResp = await pageB.request.delete(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/${sharedViewUid}`,
      {
        headers: { origin, "x-csrf-token": csrfB },
      },
    );
    expect(delBResp.status()).toBe(403);

    // Member A (unauthorized editor on allow_editor_update: false shared view) -> disabled + API 403
    const sharedTabA = pageA.getByTestId(`view-tab-${sharedViewUid}`);
    await sharedTabA.click();
    await expect(sharedTabA).toHaveAttribute("aria-selected", "true");
    await expect(pageA.getByTestId("view-save-config-btn")).toBeDisabled();
    await expect(pageA.getByTestId("view-rename-btn")).toBeDisabled();
    await expect(pageA.getByTestId("view-delete-btn")).toBeDisabled();

    const patchAResp = await pageA.request.patch(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/${sharedViewUid}`,
      {
        headers: { origin, "x-csrf-token": csrfA },
        data: { name: "Hijacked By Editor" },
      },
    );
    expect(patchAResp.status()).toBe(403);

    const delAResp = await pageA.request.delete(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/${sharedViewUid}`,
      {
        headers: { origin, "x-csrf-token": csrfA },
      },
    );
    expect(delAResp.status()).toBe(403);

    // Member B toggles Favorite on "East Team View" -> persists for B without affecting Admin!
    await expect(sharedTabB).toHaveAttribute("data-is-favorite", "false");
    const favBOnProm = pageB.waitForResponse(
      (res) =>
        res.url().includes(`/views/${sharedViewUid}/favorite`) &&
        res.request().method() === "POST",
    );
    await pageB.getByTestId("view-favorite-btn").click();
    expect((await favBOnProm).status()).toBe(200);
    await expect(sharedTabB).toHaveAttribute("data-is-favorite", "true");

    await pageB.reload();
    await expect(pageB.getByTestId(`view-tab-${sharedViewUid}`)).toHaveAttribute(
      "data-is-favorite",
      "true",
    );

    // Member B unfavorites -> Admin's favorite badge remains true!
    await pageB.getByTestId(`view-tab-${sharedViewUid}`).click();
    const favBOffProm = pageB.waitForResponse(
      (res) =>
        res.url().includes(`/views/${sharedViewUid}/favorite`) &&
        res.request().method() === "POST",
    );
    await pageB.getByTestId("view-favorite-btn").click();
    expect((await favBOffProm).status()).toBe(200);
    await expect(pageB.getByTestId(`view-tab-${sharedViewUid}`)).toHaveAttribute(
      "data-is-favorite",
      "false",
    );

    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId(`view-tab-${sharedViewUid}`)).toHaveAttribute(
      "data-is-favorite",
      "true",
    );

    // -------------------------------------------------------------------------
    // Test 4: Bilingual Switch (zh-CN <-> en) & Axe-Core 0 Violations
    // -------------------------------------------------------------------------
    await runAxe(pageAdmin);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");
    await expect(pageAdmin.getByTestId("view-tab-all")).toContainText("All Records");
    await expect(pageAdmin.getByTestId("view-save-config-btn")).toContainText("Save View");
    await expect(pageAdmin.getByTestId("view-delete-btn")).toContainText("Delete View");
    await runAxe(pageAdmin);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "简体中文" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(pageAdmin.getByTestId("view-tab-all")).toContainText("全部记录");
    await expect(pageAdmin.getByTestId("view-save-config-btn")).toContainText("保存视图");
    await runAxe(pageAdmin);

    await ctxAdmin.close();
    await ctxMemberA.close();
    await ctxMemberB.close();
  });
});
