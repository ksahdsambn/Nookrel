import { expect, test } from "./support/v030";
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

test.describe("T080 Document live & snapshot table record/view references & revocation export blocking", () => {
  test("embeds live & snapshot record/view refs, tracks source updates & snapshot refresh, blocks unauthorized & revoked exports, and passes bilingual axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);
    const SECRET_CODE = `VAULT-777-${suf}`;

    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const ctxEditor = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageEditor = await ctxEditor.newPage();

    // -------------------------------------------------------------------------
    // 1. Seed Admin, Editor, Project, Table "Assets", Saved View "Core Assets", Record A1 & Doc "Ops Report"
    // -------------------------------------------------------------------------
    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T080 Team",
          admin_username: "admin80",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin80", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    await pageAdmin.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { locale: "zh-CN" },
    });

    const editorUsername = `editor80_${suf}`;
    const uResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: editorUsername,
        password: "EditorPassword123!",
        display_name: "Editor 80",
      },
    });
    expect(uResp.status()).toBe(201);
    const editorUid = (await uResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: `T080 文档引用项目-${suf}`, timezone: "Asia/Shanghai" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const memResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: editorUid, role: "editor" },
    });
    expect(memResp.status()).toBe(200);

    // Create table "Assets" with name, cost (USD currency), secret_code (text)
    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: "Assets",
        fields: [
          { name: "name", field_type: "text", is_primary: true },
          { name: "cost", field_type: "currency", config: { default_currency: "USD", scale: 2 } },
          { name: "secret_code", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    let schemaVer = tblJson.table.schema_version as number;
    const fName = tblJson.table.fields[0].field_uid as string;
    const fCost = tblJson.table.fields[1].field_uid as string;
    const fSecret = tblJson.table.fields[2].field_uid as string;

    // Configure sensitive policy on secret_code:
    // allow_view_roles includes editor & project_admin; allow_export_roles allows project_admin/team_owner/team_admin only!
    const sensResp = await pageAdmin.request.patch(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/fields/${fSecret}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          expected_schema_version: schemaVer,
          config: {
            sensitive_policy: {
              enabled: true,
              classification: "confidential",
              allow_view_roles: ["team_owner", "team_admin", "project_admin", "editor"],
              allow_edit_roles: ["team_owner", "team_admin", "project_admin"],
              allow_export_roles: ["team_owner", "team_admin", "project_admin"],
              allow_outbound: false,
              allow_model: false,
              allow_agent: false,
            },
          },
        },
      },
    );
    expect(sensResp.status()).toBe(200);
    schemaVer = (await sensResp.json()).table?.schema_version ?? schemaVer + 1;

    // Create saved view "Core Assets"
    const viewResp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/views`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          name: "Core Assets",
          view_type: "grid",
          scope: "shared",
          config: { filter: null, sorts: [], groups: [] },
        },
      },
    );
    expect(viewResp.status()).toBe(201);
    const viewUid = (await viewResp.json()).view.view_uid as string;

    // Create record A1
    const r1Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fName]: "Server-Alpha",
            [fCost]: { amount: "30.00", currency: "USD" },
            [fSecret]: SECRET_CODE,
          },
        },
      },
    );
    expect(r1Resp.status()).toBe(201);
    const r1Json = await r1Resp.json();
    const recA1Uid = r1Json.record.record_uid as string;
    const recA1Ver = r1Json.record.version as number;

    // Create document "Ops Report"
    const docResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/docs`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        title: "Ops Report",
        blocks: [
          {
            block_type: "paragraph",
            attrs: {},
            content: [{ type: "text", text: "Operations summary with live and snapshot table references." }],
          },
        ],
      },
    });
    expect(docResp.status()).toBe(201);
    const docUid = (await docResp.json()).document.doc_uid as string;

    // -------------------------------------------------------------------------
    // 2. Admin opens Ops Report and inserts 4 table references via UI
    // -------------------------------------------------------------------------
    await pageAdmin.goto(`${BASE}/projects/${puid}/docs`);
    await pageAdmin.getByTestId(`open-doc-${docUid}`).click();
    await expect(pageAdmin.getByTestId("doc-table-refs-panel")).toBeVisible();
    await expect(pageAdmin.getByTestId("doc-table-ref-form")).toBeVisible();

    const tableSelect = pageAdmin.getByTestId("doc-tref-table-select");
    const kindSelect = pageAdmin.getByTestId("doc-tref-kind-select");
    const targetSelect = pageAdmin.getByTestId("doc-tref-target-select");
    const modeSelect = pageAdmin.getByTestId("doc-tref-mode-select");
    const insertBtn = pageAdmin.getByTestId("doc-tref-insert-btn");

    await expect(tableSelect).toHaveValue(tuid);
    await expect(targetSelect).toHaveValue(recA1Uid);

    // 2a. Insert Live Record ref to A1
    await kindSelect.selectOption("record");
    await targetSelect.selectOption(recA1Uid);
    await modeSelect.selectOption("live");
    await insertBtn.click();

    const recLiveCard = pageAdmin.locator(
      '[data-testid="doc-table-refs-list"] [data-target-kind="record"][data-ref-mode="live"]',
    );
    await expect(recLiveCard).toHaveCount(1);

    // 2b. Insert Snapshot Record ref to A1
    await kindSelect.selectOption("record");
    await targetSelect.selectOption(recA1Uid);
    await modeSelect.selectOption("snapshot");
    await insertBtn.click();

    const recSnapCard = pageAdmin.locator(
      '[data-testid="doc-table-refs-list"] [data-target-kind="record"][data-ref-mode="snapshot"]',
    );
    await expect(recSnapCard).toHaveCount(1);

    // 2c. Insert Live View ref to "Core Assets"
    await kindSelect.selectOption("view");
    await targetSelect.selectOption(viewUid);
    await modeSelect.selectOption("live");
    await insertBtn.click();

    const viewLiveCard = pageAdmin.locator(
      '[data-testid="doc-table-refs-list"] [data-target-kind="view"][data-ref-mode="live"]',
    );
    await expect(viewLiveCard).toHaveCount(1);

    // 2d. Insert Snapshot View ref to "Core Assets"
    await kindSelect.selectOption("view");
    await targetSelect.selectOption(viewUid);
    await modeSelect.selectOption("snapshot");
    await insertBtn.click();

    const viewSnapCard = pageAdmin.locator(
      '[data-testid="doc-table-refs-list"] [data-target-kind="view"][data-ref-mode="snapshot"]',
    );
    await expect(viewSnapCard).toHaveCount(1);

    // -------------------------------------------------------------------------
    // 3. Verify all 4 cards render initial data and neither snapshot is stale
    // -------------------------------------------------------------------------
    for (const card of [recLiveCard, recSnapCard, viewLiveCard, viewSnapCard]) {
      await expect(card).toContainText("Server-Alpha");
      await expect(card).toContainText("USD 30.00");
      await expect(card).toHaveAttribute("data-ref-status", "ok");
    }
    await expect(recSnapCard).toHaveAttribute("data-source-updated", "false");
    await expect(viewSnapCard).toHaveAttribute("data-source-updated", "false");

    const recSnapUid = ((await recSnapCard.getAttribute("data-testid")) ?? "").replace(
      "doc-tref-card-",
      "",
    );
    const viewSnapUid = ((await viewSnapCard.getAttribute("data-testid")) ?? "").replace(
      "doc-tref-card-",
      "",
    );
    expect(recSnapUid).toBeTruthy();
    expect(viewSnapUid).toBeTruthy();
    await expect(pageAdmin.getByTestId(`doc-tref-stale-${recSnapUid}`)).toHaveCount(0);
    await expect(pageAdmin.getByTestId(`doc-tref-stale-${viewSnapUid}`)).toHaveCount(0);

    // -------------------------------------------------------------------------
    // 4. Mutate source data: update A1 -> Server-Alpha-V2 / USD 45.00 & add A2 -> Server-Beta / USD 15.00
    // -------------------------------------------------------------------------
    const patchR1 = await pageAdmin.request.patch(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/${recA1Uid}`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          expected_version: recA1Ver,
          expected_schema_version: schemaVer,
          values: {
            [fName]: "Server-Alpha-V2",
            [fCost]: { amount: "45.00", currency: "USD" },
          },
        },
      },
    );
    expect(patchR1.status()).toBe(200);

    const r2Resp = await pageAdmin.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
      {
        headers: { origin, "x-csrf-token": csrfAdm },
        data: {
          values: {
            [fName]: "Server-Beta",
            [fCost]: { amount: "15.00", currency: "USD" },
          },
        },
      },
    );
    expect(r2Resp.status()).toBe(201);

    // -------------------------------------------------------------------------
    // 5. Reload references: live cards update, snapshot cards freeze & show stale banners
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId("doc-tref-reload-btn").click();

    // Live record updated
    await expect(recLiveCard).toContainText("Server-Alpha-V2");
    await expect(recLiveCard).toContainText("USD 45.00");

    // Snapshot record frozen & marked stale
    await expect(recSnapCard).toContainText("Server-Alpha");
    await expect(recSnapCard).not.toContainText("Server-Alpha-V2");
    await expect(recSnapCard).toContainText("USD 30.00");
    await expect(recSnapCard).toHaveAttribute("data-source-updated", "true");
    await expect(pageAdmin.getByTestId(`doc-tref-stale-${recSnapUid}`)).toBeVisible();

    // Live view updated with 2 rows
    await expect(viewLiveCard).toContainText("Server-Alpha-V2");
    await expect(viewLiveCard).toContainText("Server-Beta");
    await expect(viewLiveCard.locator("tbody tr")).toHaveCount(2);

    // Snapshot view frozen with 1 row & marked stale
    await expect(viewSnapCard).toContainText("Server-Alpha");
    await expect(viewSnapCard).not.toContainText("Server-Beta");
    await expect(viewSnapCard.locator("tbody tr")).toHaveCount(1);
    await expect(viewSnapCard).toHaveAttribute("data-source-updated", "true");
    await expect(pageAdmin.getByTestId(`doc-tref-stale-${viewSnapUid}`)).toBeVisible();

    // -------------------------------------------------------------------------
    // 6. Refresh Snapshot on record snapshot card -> updates in place & clears stale flag
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId(`doc-tref-refresh-${recSnapUid}`).click();
    await expect(recSnapCard).toContainText("Server-Alpha-V2");
    await expect(recSnapCard).toContainText("USD 45.00");
    await expect(recSnapCard).toHaveAttribute("data-source-updated", "false");
    await expect(pageAdmin.getByTestId(`doc-tref-stale-${recSnapUid}`)).toHaveCount(0);

    // -------------------------------------------------------------------------
    // 7. Verify Admin can export Ops Report to Markdown, DOCX & PDF (200 OK)
    // -------------------------------------------------------------------------
    await pageAdmin.getByTestId("doc-export-md-btn").click();
    await expect(pageAdmin.getByTestId("doc-exported-md")).toContainText("Server-Alpha-V2");

    const adminMdResp = await pageAdmin.request.get(`${BASE}/api/v1/docs/${docUid}/export/markdown`);
    expect(adminMdResp.status()).toBe(200);
    const adminMdJson = await adminMdResp.json();
    expect(adminMdJson.export.markdown).toContain("Server-Alpha-V2");

    const adminDocxResp = await pageAdmin.request.get(`${BASE}/api/v1/docs/${docUid}/export/docx`);
    expect(adminDocxResp.status()).toBe(200);
    const adminDocxBuf = await adminDocxResp.body();
    expect(adminDocxBuf[0]).toBe(0x50); // P
    expect(adminDocxBuf[1]).toBe(0x4b); // K

    const adminPdfResp = await pageAdmin.request.get(`${BASE}/api/v1/docs/${docUid}/export/pdf`);
    expect(adminPdfResp.status()).toBe(200);
    const adminPdfBuf = await adminPdfResp.body();
    expect(adminPdfBuf.subarray(0, 8).toString("ascii")).toBe("%PDF-1.4");

    // -------------------------------------------------------------------------
    // 8. Bilingual switch (zh-CN <-> en) & axe-core audit (0 violations in both locales)
    // -------------------------------------------------------------------------
    await runAxe(pageAdmin);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "English" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();

    await expect(pageAdmin.getByTestId("doc-table-refs-panel")).toContainText(
      /Table References|Record & View References/,
    );
    await expect(pageAdmin.getByTestId("doc-tref-reload-btn")).toHaveText(/Refresh|Reload References/);
    await runAxe(pageAdmin);

    await pageAdmin.getByTestId("tool-avatar").click();
    await pageAdmin.getByRole("button", { name: "简体中文" }).click();
    await pageAdmin.getByTestId("tool-avatar").click();

    await expect(pageAdmin.getByTestId("doc-table-refs-panel")).toContainText(/数据表引用|记录与视图引用/);
    await expect(pageAdmin.getByTestId("doc-tref-reload-btn")).toHaveText(/刷新|刷新引用/);

    // -------------------------------------------------------------------------
    // 9. Sensitive Export Blocking (BOTH Live & Snapshot) for Editor
    // -------------------------------------------------------------------------
    const lrEd = await pageEditor.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: editorUsername, password: "EditorPassword123!" },
      headers: { origin },
    });
    expect(lrEd.status()).toBe(200);
    const csrfEd = (await lrEd.json()).csrf_token as string;
    await pageEditor.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrfEd },
      data: { locale: "zh-CN" },
    });

    // 9a. Preflight returns allowed: false with blocked refs for BOTH live and snapshot
    const preflightResp = await pageEditor.request.get(
      `${BASE}/api/v1/docs/${docUid}/table-refs/export-preflight`,
    );
    expect(preflightResp.status()).toBe(200);
    const preflightJson = await preflightResp.json();
    expect(preflightJson.preflight.allowed).toBe(false);
    const blockedRefs = preflightJson.preflight.blocked_refs as Array<{ ref_mode?: string }>;
    expect(blockedRefs.length).toBeGreaterThanOrEqual(2);
    expect(blockedRefs.some((b) => b.ref_mode === "live")).toBe(true);
    expect(blockedRefs.some((b) => b.ref_mode === "snapshot")).toBe(true);

    // 9b. All 3 export endpoints return 403 EXPORT_REF_UNAUTHORIZED with ZERO secret leak
    for (const fmt of ["markdown", "docx", "pdf"] as const) {
      const expResp = await pageEditor.request.get(`${BASE}/api/v1/docs/${docUid}/export/${fmt}`);
      expect(expResp.status()).toBe(403);
      const rawText = await expResp.text();
      expect(rawText).not.toContain(SECRET_CODE);
      const parsed = JSON.parse(rawText) as { code?: string; message_id?: string };
      expect(parsed.code).toBe("EXPORT_REF_UNAUTHORIZED");
      expect(parsed.message_id).toBe("docs.table_ref.export_blocked");
    }

    // 9c. Editor triggers Markdown export in browser UI -> sees doc-export-blocked-banner & zero exported content
    await pageEditor.goto(`${BASE}/projects/${puid}/docs`);
    await pageEditor.getByTestId(`open-doc-${docUid}`).click();
    await expect(pageEditor.getByTestId("doc-table-refs-panel")).toBeVisible();
    await pageEditor.getByTestId("doc-export-md-btn").click();
    await expect(pageEditor.getByTestId("doc-export-blocked-banner")).toBeVisible();
    await expect(pageEditor.getByTestId("doc-exported-md")).toHaveCount(0);
    await runAxe(pageEditor);

    // -------------------------------------------------------------------------
    // 10. Full Project Revocation: remove Editor from project -> zero data/export leak
    // -------------------------------------------------------------------------
    const rmResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members/remove`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: editorUid },
    });
    expect(rmResp.status()).toBe(200);

    const revokedEndpoints = [
      `/api/v1/docs/${docUid}/table-refs`,
      `/api/v1/docs/${docUid}/table-refs/export-preflight`,
      `/api/v1/docs/${docUid}/export/markdown`,
      `/api/v1/docs/${docUid}/export/docx`,
      `/api/v1/docs/${docUid}/export/pdf`,
    ];
    for (const ep of revokedEndpoints) {
      const resp = await pageEditor.request.get(`${BASE}${ep}`);
      expect([403, 404]).toContain(resp.status());
      const bodyText = await resp.text();
      expect(bodyText).not.toContain("Server-Alpha");
      expect(bodyText).not.toContain(SECRET_CODE);
    }

    await ctxAdmin.close();
    await ctxEditor.close();
  });
});
