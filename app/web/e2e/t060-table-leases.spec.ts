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
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

test.describe("T060 Table schema lease, record lease & conflict rejection", () => {
  test("enforces row lease isolation, schema lease takeover, and stale schema rejection with 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctxAdmin = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const ctxEditor = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const pageAdmin = await ctxAdmin.newPage();
    const pageEditor = await ctxEditor.newPage();

    const st0 = await (await pageAdmin.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await pageAdmin.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T060 Team",
          admin_username: "admin60",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lrAdm = await pageAdmin.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin60", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lrAdm.status()).toBe(200);
    const csrfAdm = (await lrAdm.json()).csrf_token as string;

    const uResp = await pageAdmin.request.post(`${BASE}/api/v1/auth/admin/users`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        username: "editor60",
        password: "EditorPassword123!",
        display_name: "Editor 60",
      },
    });
    expect(uResp.status()).toBe(201);
    const editorUid = (await uResp.json()).user_uid as string;

    const projResp = await pageAdmin.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { name: "T060 并发控制项目" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    const memResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/members`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { subject_uid: editorUid, role: "editor" },
    });
    expect(memResp.status()).toBe(200);

    // Create table + 2 records
    const tblResp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: {
        name: "租约测试表",
        fields: [
          { name: "标题", field_type: "text", is_primary: true },
          { name: "状态", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const f1 = tblJson.table.fields[0].field_uid as string;
    const f2 = tblJson.table.fields[1].field_uid as string;

    const r1Resp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { values: { [f1]: "第1行", [f2]: "初始" } },
    });
    const rec1 = (await r1Resp.json()).record.record_uid as string;

    const r2Resp = await pageAdmin.request.post(`${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`, {
      headers: { origin, "x-csrf-token": csrfAdm },
      data: { values: { [f1]: "第2行", [f2]: "初始" } },
    });
    const rec2 = (await r2Resp.json()).record.record_uid as string;

    // Login editor60 in second browser context
    const lrEd = await pageEditor.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "editor60", password: "EditorPassword123!" },
      headers: { origin },
    });
    expect(lrEd.status()).toBe(200);

    // Both navigate to tables page
    await pageAdmin.goto(`${BASE}/projects/${puid}/tables`);
    await pageEditor.goto(`${BASE}/projects/${puid}/tables`);
    await expect(pageAdmin.getByTestId("basic-records-table")).toBeVisible();
    await expect(pageEditor.getByTestId("basic-records-table")).toBeVisible();

    // 1. Editor acquires row lease on rec1 via clicking Edit
    await pageEditor.getByTestId(`edit-record-btn-${rec1}`).click();
    await expect(pageEditor.getByTestId("record-editor-form")).toBeVisible();

    // Admin tries to edit rec1 -> blocked by row lease!
    await pageAdmin.getByTestId(`edit-record-btn-${rec1}`).click();
    await expect(pageAdmin.getByTestId("tables-error")).toBeVisible();

    // Admin CAN still edit rec2 independently!
    await pageAdmin.getByTestId(`edit-record-btn-${rec2}`).click();
    await expect(pageAdmin.getByTestId("record-editor-form")).toBeVisible();
    await pageAdmin.getByTestId(`record-input-${f2}`).fill("第2行独立保存");
    await pageAdmin.getByTestId("save-record-btn").click();
    await expect(pageAdmin.getByTestId(`cell-${rec2}-${f2}`)).toHaveText("第2行独立保存");

    // Editor saves rec1 & releases lease
    await pageEditor.getByTestId(`record-input-${f2}`).fill("第1行成功");
    await pageEditor.getByTestId("save-record-btn").click();
    await expect(pageEditor.getByTestId(`cell-${rec1}-${f2}`)).toHaveText("第1行成功");

    // 2. Editor locks table schema -> Admin sees lock and takes over with reason
    await pageEditor.getByTestId("acquire-schema-lease-btn").click();
    await expect(pageEditor.getByTestId("schema-lease-self-badge")).toBeVisible();

    await pageAdmin.getByTestId("refresh-table-btn").click();
    await expect(pageAdmin.getByTestId("schema-lease-other-badge")).toBeVisible();
    await pageAdmin.getByTestId("schema-takeover-reason-input").fill("管理员接管结构编辑");
    await pageAdmin.getByTestId("takeover-schema-lease-btn").click();
    await expect(pageAdmin.getByTestId("tables-info")).toBeVisible();
    await expect(pageAdmin.getByTestId("schema-lease-self-badge")).toBeVisible();

    // Admin adds a field while holding taken-over lease (schema_version increments!)
    await pageAdmin.getByTestId("new-field-name-input").fill("新字段");
    await pageAdmin.getByTestId("add-field-btn").click();
    await expect(pageAdmin.getByTestId("field-list").locator("li")).toHaveCount(3);

    // Editor still holds stale schema_version & stale lease_token -> trying to add a field fails with error alert!
    await pageEditor.getByTestId("new-field-name-input").fill("过期页签字段");
    await pageEditor.getByTestId("add-field-btn").click();
    await expect(pageEditor.getByTestId("tables-error")).toBeVisible();

    await runAxe(pageAdmin);
    await ctxAdmin.close();
    await ctxEditor.close();
  });
});
