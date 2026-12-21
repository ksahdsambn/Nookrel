import { expect, test } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const BASE = process.env.NOOKREL_E2E_BASE_URL ?? "http://127.0.0.1:18080";
const INIT_TOKEN = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

// Valid 1x1 red pixel PNG (68 bytes)
const TINY_PNG_BYTES = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
  "base64",
);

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
  is_required?: boolean;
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

interface ApiFormReceipt {
  submission_uid: string;
  receipt_code: string;
  table_uid: string;
  view_uid: string;
  record_uid: string;
  deep_link: string;
  deduplicated: boolean;
  submitted_by_uid: string;
  created_at_ms: number;
}

async function fetchAllRecords(
  page: import("@playwright/test").Page,
  puid: string,
  tuid: string,
): Promise<ApiRecordItem[]> {
  const resp = await page.request.get(
    `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records?limit=50`,
  );
  expect(resp.status()).toBe(200);
  const data = (await resp.json()) as { records: ApiRecordItem[] };
  return data.records;
}

async function seedProjectPngFile(
  page: import("@playwright/test").Page,
  origin: string,
  csrf: string,
  puid: string,
  fileName: string,
): Promise<string> {
  const initRes = await page.request.post(`${BASE}/api/v1/projects/${puid}/uploads`, {
    headers: { origin, "x-csrf-token": csrf },
    data: {
      file_name: fileName,
      declared_mime: "image/png",
      folder_uid: null,
      total_size_bytes: TINY_PNG_BYTES.length,
      chunk_size_bytes: 256 * 1024,
    },
  });
  expect(initRes.status()).toBeLessThan(300);
  const { session_uid } = (await initRes.json()) as { session_uid: string };

  const chunkRes = await page.request.put(
    `${BASE}/api/v1/projects/${puid}/uploads/${session_uid}/chunks/0`,
    {
      headers: {
        origin,
        "x-csrf-token": csrf,
        "content-type": "application/octet-stream",
      },
      data: TINY_PNG_BYTES,
    },
  );
  expect(chunkRes.status()).toBeLessThan(300);

  const compRes = await page.request.post(
    `${BASE}/api/v1/projects/${puid}/uploads/${session_uid}/complete`,
    {
      headers: { origin, "x-csrf-token": csrf },
      data: {},
    },
  );
  expect(compRes.status()).toBeLessThan(300);

  const listRes = await page.request.get(`${BASE}/api/v1/projects/${puid}/files`);
  expect(listRes.status()).toBe(200);
  const files = ((await listRes.json()) as { files: Array<{ file_uid: string; name: string }> })
    .files;
  const match = files.find((f) => f.name === fileName) ?? files[0];
  expect(match).toBeTruthy();
  return match!.file_uid;
}

test.describe("T074 Structured Table Gallery & Form Views, 5-View Cross-Identity & T071 View Ops Regression", () => {
  test("verifies form validation/receipt/idempotency, 5-view record_uid parity with gallery cover & detail drawer, common view ops, viewer readonly, bilingual & axe", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);

    const nowYm = new Date().toISOString().slice(0, 7);
    const d10 = `${nowYm}-10`;
    const d14 = `${nowYm}-14`;

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const ctxViewer = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageViewer = await ctxViewer.newPage();

    // -------------------------------------------------------------------------
    // 0. Seed Admin (owner), Member B (viewer), Project, Table, Record R1 + 1x1 PNG Cover
    // -------------------------------------------------------------------------
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T074 Team",
          admin_username: "admin74",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin74", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const viewerName = `viewer_gf_${suf}`;
    const uBResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: viewerName,
        password: "ViewerPassword123!",
        display_name: "Member B Gallery Form Viewer",
      },
    });
    expect(uBResp.status()).toBe(201);
    const viewerUid = (await uBResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T074 画廊与表单视图项目-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const addBResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: viewerUid, role: "viewer" },
    });
    expect(addBResp.status()).toBe(200);

    // Table with title (required), status (todo/doing/done), due_date (date), note (text)
    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: `T074 资产与收集表-${suf}`,
        fields: [
          { name: "标题", field_type: "text", is_primary: true, is_required: true },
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
          { name: "截止日期", field_type: "date" },
          { name: "备注", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    let schemaVer = tblJson.table.schema_version as number;
    const fields = tblJson.table.fields as ApiFieldDef[];
    expect(fields.length).toBe(4);

    const fTitle = fields[0]!.field_uid;
    const fStatus = fields[1]!.field_uid;
    const fDueDate = fields[2]!.field_uid;
    const fNote = fields[3]!.field_uid;

    // Ensure title field is strictly marked is_required: true
    if (!fields[0]!.is_required) {
      const reqPatchResp = await pageAdmin.request.patch(
        `${BASE}/api/v1/projects/${puid}/tables/${tuid}/fields/${fTitle}`,
        {
          headers: { origin, "x-csrf-token": csrfAdm },
          data: {
            is_required: true,
            expected_schema_version: schemaVer,
          },
        },
      );
      expect(reqPatchResp.status()).toBe(200);
      schemaVer += 1;
    }

    const statusOpts = fields[1]!.config?.options ?? [];
    const optTodo = statusOpts.find((o) => o.label === "todo")!.id;
    const optDoing = statusOpts.find((o) => o.label === "doing")!.id;

    // Seed initial record R1
    const r1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fTitle]: "Cover Asset R1",
            [fStatus]: optTodo,
            [fDueDate]: d10,
            [fNote]: "Initial seeded asset",
          },
        },
      },
    );
    expect(r1Resp.status()).toBe(201);
    const r1 = (await r1Resp.json()).record.record_uid as string;

    // Upload real tiny 1x1 PNG file and attach to R1
    const pngFileUid = await seedProjectPngFile(
      pageAdmin,
      origin,
      csrfAdm,
      puid,
      `cover-${suf}.png`,
    );
    const attachResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/${r1}/attachments`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: { file_uid: pngFileUid },
      },
    );
    expect(attachResp.status()).toBeLessThan(300);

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
    // Test 1: In-Project Form Validation, Submission Receipt & Idempotency
    // -------------------------------------------------------------------------
    await pageAdmin.goto(tablesUrl);
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();

    // Admin creates a shared form view "Intake Form" via SavedViewsBar
    await pageAdmin.getByTestId("view-create-open-btn").click();
    await pageAdmin.getByTestId("view-create-name-input").fill("Intake Form");
    await pageAdmin.getByTestId("view-create-type-select").selectOption("form");
    await pageAdmin.getByTestId("view-create-scope-select").selectOption("shared");
    const createFormProm = pageAdmin.waitForResponse(
      (res) => res.url().endsWith(`/tables/${tuid}/views`) && res.request().method() === "POST",
    );
    const loadFormProm = pageAdmin.waitForResponse(
      (res) => res.url().endsWith("/form") && res.request().method() === "GET",
    );
    await pageAdmin.getByTestId("view-create-submit-btn").click();
    const createFormResp = await createFormProm;
    expect(createFormResp.status()).toBeLessThan(300);
    const formView = (await createFormResp.json()).view as ApiViewSummary;
    const formViewUid = formView.view_uid;
    expect(formView.view_type).toBe("form");
    expect((await loadFormProm).status()).toBe(200);

    const formTabAdmin = pageAdmin.getByTestId(`view-tab-${formViewUid}`);
    await expect(formTabAdmin).toBeVisible();
    await expect(formTabAdmin).toHaveAttribute("data-view-type", "form");
    await expect(formTabAdmin).toHaveAttribute("data-scope", "shared");
    await expect(pageAdmin.getByTestId("table-form-view")).toBeVisible();

    // Click Submit with empty required title -> form-error shown and zero records created
    await pageAdmin.getByTestId("form-submit-btn").click();
    await expect(pageAdmin.getByTestId("form-error")).toBeVisible();
    const recsAfterInvalid = await fetchAllRecords(pageAdmin, puid, tuid);
    expect(recsAfterInvalid.length).toBe(1);

    // Fill title, status, due_date, note -> submit -> 201 + receipt with newRecordUid
    await pageAdmin.getByTestId(`form-field-${fTitle}`).fill("Form Record Alpha");
    await pageAdmin.getByTestId(`form-field-${fStatus}`).selectOption(optDoing);
    await pageAdmin.getByTestId(`form-field-${fDueDate}`).fill(d14);
    await pageAdmin.getByTestId(`form-field-${fNote}`).fill("Submitted via form");

    const submitProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${formViewUid}/form/submit`) &&
        res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("form-submit-btn").click();
    const submitResp = await submitProm;
    expect(submitResp.status()).toBe(201);
    const submitReqBody = submitResp.request().postDataJSON() as {
      idempotency_key: string;
      values: Record<string, unknown>;
    };
    const sentIdemKey = submitReqBody.idempotency_key;
    expect(typeof sentIdemKey).toBe("string");
    expect(sentIdemKey.length).toBeGreaterThan(0);

    const receipt = (await submitResp.json()) as ApiFormReceipt;
    const newRecordUid = receipt.record_uid;
    expect(newRecordUid).toBeTruthy();
    expect(receipt.deduplicated).toBe(false);

    await expect(pageAdmin.getByTestId("form-receipt")).toBeVisible();
    await expect(pageAdmin.getByTestId("form-receipt-code")).toContainText(receipt.receipt_code);
    await expect(pageAdmin.getByTestId("form-receipt-record-uid")).toContainText(newRecordUid);
    await expect(pageAdmin.getByTestId("form-receipt-open-record")).toBeVisible();

    // Re-submit the SAME idempotency_key via API -> 200 OK, deduplicated: true, SAME record_uid, count unchanged
    const dupSubmitResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/${formViewUid}/form/submit`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          idempotency_key: sentIdemKey,
          values: {
            [fTitle]: "Form Record Alpha",
            [fStatus]: optDoing,
            [fDueDate]: d14,
            [fNote]: "Submitted via form",
          },
        },
      },
    );
    expect(dupSubmitResp.status()).toBe(200);
    const dupReceipt = (await dupSubmitResp.json()) as ApiFormReceipt;
    expect(dupReceipt.deduplicated).toBe(true);
    expect(dupReceipt.record_uid).toBe(newRecordUid);

    const recsAfterSubmit = await fetchAllRecords(pageAdmin, puid, tuid);
    expect(recsAfterSubmit.length).toBe(2);

    // -------------------------------------------------------------------------
    // Test 2: All 4 Other Views Locate Same record_uid + Gallery Cover & Detail Drawer
    // -------------------------------------------------------------------------
    // 2a. Grid (view-tab-all)
    await pageAdmin.getByTestId("view-tab-all").click();
    await expect(pageAdmin.getByTestId("virtual-table-grid")).toBeVisible();
    const gridRow = pageAdmin.getByTestId(`grid-row-${newRecordUid}`);
    await expect(gridRow).toBeVisible();
    await expect(gridRow).toContainText("Form Record Alpha");

    // 2b. Kanban (records-view-kanban-btn) -> newRecordUid in doing column
    const kanbanQueryProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/kanban/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("records-view-kanban-btn").click();
    expect((await kanbanQueryProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId("table-kanban-view")).toBeVisible();
    await expect(
      pageAdmin.getByTestId(`kanban-col-${optDoing}`).getByTestId(`kanban-card-${newRecordUid}`),
    ).toBeVisible();

    // 2c. Calendar (records-view-calendar-btn) -> newRecordUid on <currentMonth>-14
    const calQueryProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/calendar/query") && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("records-view-calendar-btn").click();
    expect((await calQueryProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId("table-calendar-view")).toBeVisible();
    await expect(
      pageAdmin.getByTestId(`calendar-day-${d14}`).getByTestId(`calendar-event-${newRecordUid}`),
    ).toBeVisible();

    // 2d. Gallery saved view "Asset Gallery" -> both R1 (with /preview <img> cover) & newRecordUid appear
    await pageAdmin.getByTestId("view-create-open-btn").click();
    await pageAdmin.getByTestId("view-create-name-input").fill("Asset Gallery");
    await pageAdmin.getByTestId("view-create-type-select").selectOption("gallery");
    await pageAdmin.getByTestId("view-create-scope-select").selectOption("shared");
    const createGalProm = pageAdmin.waitForResponse(
      (res) => res.url().endsWith(`/tables/${tuid}/views`) && res.request().method() === "POST",
    );
    const loadGalProm = pageAdmin.waitForResponse(
      (res) => res.url().includes("/views/gallery") && res.request().method() === "GET",
    );
    await pageAdmin.getByTestId("view-create-submit-btn").click();
    const createGalResp = await createGalProm;
    expect(createGalResp.status()).toBeLessThan(300);
    const galView = (await createGalResp.json()).view as ApiViewSummary;
    const galViewUid = galView.view_uid;
    expect(galView.view_type).toBe("gallery");
    expect((await loadGalProm).status()).toBe(200);

    const galTabAdmin = pageAdmin.getByTestId(`view-tab-${galViewUid}`);
    await expect(galTabAdmin).toBeVisible();
    await expect(galTabAdmin).toHaveAttribute("data-view-type", "gallery");
    await expect(pageAdmin.getByTestId("table-gallery-view")).toBeVisible();

    const r1Card = pageAdmin.getByTestId(`gallery-card-${r1}`);
    const alphaCard = pageAdmin.getByTestId(`gallery-card-${newRecordUid}`);
    await expect(r1Card).toBeVisible();
    await expect(alphaCard).toBeVisible();

    const r1CoverImg = r1Card.locator("img");
    await expect(r1CoverImg).toBeVisible();
    const coverSrc = await r1CoverImg.getAttribute("src");
    expect(coverSrc ?? "").toContain("/preview");

    // Click gallery card -> RecordDetailDrawer opens for newRecordUid showing "Form Record Alpha"
    await alphaCard.click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toBeVisible();
    await expect(pageAdmin.getByTestId("record-detail-uid")).toContainText(newRecordUid);
    await expect(pageAdmin.getByTestId(`record-detail-field-${fTitle}`)).toHaveValue(
      "Form Record Alpha",
    );
    await pageAdmin.getByTestId("record-detail-close").click();
    await expect(pageAdmin.getByTestId("record-detail-drawer")).toHaveCount(0);

    // -------------------------------------------------------------------------
    // Test 3: T071 Common View Ops Regression on Gallery & Form + Viewer Readonly
    // -------------------------------------------------------------------------
    // Rename gallery view "Asset Gallery" -> "Media Gallery"
    await pageAdmin.getByTestId("view-rename-btn").click();
    await pageAdmin.getByTestId("view-rename-input").fill("Media Gallery");
    const renameGalProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${galViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-rename-confirm-btn").click();
    expect((await renameGalProm).status()).toBe(200);
    await expect(galTabAdmin).toContainText("Media Gallery");

    // Duplicate gallery view & delete duplicate
    const dupGalProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${galViewUid}/duplicate`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-duplicate-btn").click();
    const dupGalResp = await dupGalProm;
    expect(dupGalResp.status()).toBeLessThan(300);
    const dupGalView = (await dupGalResp.json()).view as ApiViewSummary;
    const dupGalUid = dupGalView.view_uid;
    expect(dupGalView.view_type).toBe("gallery");
    await expect(pageAdmin.getByTestId(`view-tab-${dupGalUid}`)).toBeVisible();

    const delDupGalProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${dupGalUid}`) && res.request().method() === "DELETE",
    );
    await pageAdmin.getByTestId("view-delete-btn").click();
    expect((await delDupGalProm).status()).toBe(200);
    await expect(pageAdmin.getByTestId(`view-tab-${dupGalUid}`)).toHaveCount(0);

    // Select "Media Gallery", toggle favorite & set default
    await galTabAdmin.click();
    await expect(galTabAdmin).toHaveAttribute("aria-selected", "true");

    const favGalProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${galViewUid}/favorite`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-favorite-btn").click();
    expect((await favGalProm).status()).toBe(200);
    await expect(galTabAdmin).toHaveAttribute("data-is-favorite", "true");

    const defGalProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${galViewUid}/default`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-default-btn").click();
    expect((await defGalProm).status()).toBe(200);
    await expect(galTabAdmin).toHaveAttribute("data-is-default", "true");

    // Rename & favorite form view
    await formTabAdmin.click();
    await expect(pageAdmin.getByTestId("table-form-view")).toBeVisible();

    await pageAdmin.getByTestId("view-rename-btn").click();
    await pageAdmin.getByTestId("view-rename-input").fill("Project Intake Form");
    const renameFormProm = pageAdmin.waitForResponse(
      (res) => res.url().includes(`/views/${formViewUid}`) && res.request().method() === "PATCH",
    );
    await pageAdmin.getByTestId("view-rename-confirm-btn").click();
    expect((await renameFormProm).status()).toBe(200);
    await expect(formTabAdmin).toContainText("Project Intake Form");

    const favFormProm = pageAdmin.waitForResponse(
      (res) =>
        res.url().includes(`/views/${formViewUid}/favorite`) && res.request().method() === "POST",
    );
    await pageAdmin.getByTestId("view-favorite-btn").click();
    expect((await favFormProm).status()).toBe(200);
    await expect(formTabAdmin).toHaveAttribute("data-is-favorite", "true");

    // Reload -> verify Gallery default/favorite & Form rename/favorite persisted
    await pageAdmin.reload();
    await expect(pageAdmin.getByTestId("saved-views-bar")).toBeVisible();
    await expect(galTabAdmin).toHaveAttribute("aria-selected", "true");
    await expect(galTabAdmin).toHaveAttribute("data-is-default", "true");
    await expect(galTabAdmin).toHaveAttribute("data-is-favorite", "true");
    await expect(galTabAdmin).toContainText("Media Gallery");
    await expect(pageAdmin.getByTestId("table-gallery-view")).toBeVisible();
    await expect(pageAdmin.getByTestId(`gallery-card-${newRecordUid}`)).toBeVisible();

    await expect(formTabAdmin).toContainText("Project Intake Form");
    await expect(formTabAdmin).toHaveAttribute("data-is-favorite", "true");

    // Viewer logs in on Context B -> opens Form view -> readonly notice, disabled controls, API 403
    await pageViewer.goto(tablesUrl);
    await expect(pageViewer.getByTestId("saved-views-bar")).toBeVisible();
    const formTabViewer = pageViewer.getByTestId(`view-tab-${formViewUid}`);
    await expect(formTabViewer).toBeVisible();
    await formTabViewer.click();
    await expect(pageViewer.getByTestId("table-form-view")).toBeVisible();

    await expect(pageViewer.getByTestId("form-readonly-notice")).toBeVisible();
    await expect(pageViewer.getByTestId("form-submit-btn")).toBeDisabled();
    await expect(pageViewer.getByTestId("view-save-config-btn")).toBeDisabled();
    await expect(pageViewer.getByTestId("view-rename-btn")).toBeDisabled();
    await expect(pageViewer.getByTestId("view-delete-btn")).toBeDisabled();

    // Direct API POST .../form/submit returns 403 for Viewer
    const viewerSubmitResp = await pageViewer.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views/${formViewUid}/form/submit`,
      {
        headers: { origin, "x-csrf-token": csrfB },
        data: {
          idempotency_key: `viewer_forbidden_${suf}`,
          values: {
            [fTitle]: "Unauthorized Entry",
          },
        },
      },
    );
    expect(viewerSubmitResp.status()).toBe(403);

    // -------------------------------------------------------------------------
    // Test 4: Bilingual Switch (zh-CN <-> en) & Axe-Core 0 Violations on BOTH Gallery & Form
    // -------------------------------------------------------------------------
    // Axe on Gallery (zh-CN) + Viewer Form (zh-CN)
    await runAxe(pageAdmin);
    await runAxe(pageViewer);

    // Axe on Admin Form (zh-CN)
    await formTabAdmin.click();
    await expect(pageAdmin.getByTestId("table-form-view")).toBeVisible();
    await expect(pageAdmin.getByTestId("form-submit-btn")).toContainText("提交记录");
    await runAxe(pageAdmin);

    // Switch zh-CN -> en (closing tool-avatar popover!)
    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "en");

    // Verify Form view in English + Axe
    await expect(pageAdmin.getByTestId("form-submit-btn")).toContainText("Submit Record");
    await runAxe(pageAdmin);

    // Switch to Gallery view in English + Axe
    await galTabAdmin.click();
    await expect(pageAdmin.getByTestId("table-gallery-view")).toBeVisible();
    await expect(pageAdmin.getByTestId(`gallery-card-${newRecordUid}`)).toContainText(
      "No cover attachment",
    );
    await runAxe(pageAdmin);

    // Switch en -> zh-CN (closing tool-avatar popover!)
    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "简体中文" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();
    await expect(pageAdmin.locator("html")).toHaveAttribute("lang", "zh-CN");

    // Verify Gallery view in zh-CN + Axe
    await expect(pageAdmin.getByTestId(`gallery-card-${newRecordUid}`)).toContainText(
      "暂无封面附件",
    );
    await runAxe(pageAdmin);

    // Verify Form view in zh-CN + Axe
    await formTabAdmin.click();
    await expect(pageAdmin.getByTestId("table-form-view")).toBeVisible();
    await expect(pageAdmin.getByTestId("form-submit-btn")).toContainText("提交记录");
    await runAxe(pageAdmin);

    await ctxAdmin.close();
    await ctxViewer.close();
  });
});
