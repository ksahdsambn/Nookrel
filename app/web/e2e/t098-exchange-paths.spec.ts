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

test.describe("T098 File Exchange Paths, Separate Authz & Table Import Sessions", () => {
  test("archives original, opens editable workbook copy, creates & cancels table import session with zero records, enforces original privacy, and passes bilingual axe-core", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T098 Team",
          admin_username: "admin98",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const loginRes = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin98", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await loginRes.json()).csrf_token as string;

    // Create a second non-admin editor user
    const editorUser = `ed98_${suf}`;
    const uRes = await page.request.post(`${BASE}/api/v1/auth/admin/users`, {
      data: { username: editorUser, password: "EditorPassword123!" },
      headers: { origin, "x-csrf-token": csrf },
    });
    const editorUid = (await uRes.json()).user_uid as string;

    // Create project & add editor
    const projRes = await page.request.post(`${BASE}/api/v1/projects`, {
      data: { name: `EX98 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const projectUid = (await projRes.json()).project.project_uid as string;
    await page.request.post(`${BASE}/api/v1/projects/${projectUid}/members`, {
      data: { subject_uid: editorUid, role: "editor" },
      headers: { origin, "x-csrf-token": csrf },
    });

    // Generate a real valid XLSX via workbook export endpoint
    const wbSeed = await page.request.post(`${BASE}/api/v1/projects/${projectUid}/workbooks`, {
      data: { name: `Seed98 ${suf}` },
      headers: { origin, "x-csrf-token": csrf },
    });
    const seedWbUid = (await wbSeed.json()).workbook.workbook_uid as string;
    const xlsxResp = await page.request.get(
      `${BASE}/api/v1/projects/${projectUid}/workbooks/${seedWbUid}/export/xlsx`,
    );
    expect(xlsxResp.status()).toBe(200);
    const xlsxBuf = await xlsxResp.body();

    // Upload the XLSX file via File Center UI
    await page.goto(`${BASE}/projects/${projectUid}/files`, { waitUntil: "networkidle" });
    await expect(page.getByTestId("file-center-view")).toBeVisible();
    await page.getByTestId("file-upload-input").setInputFiles({
      name: `assets_${suf}.xlsx`,
      mimeType: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
      buffer: xlsxBuf,
    });
    await expect(page.getByText(`assets_${suf}.xlsx`)).toBeVisible({ timeout: 15_000 });

    // Select the uploaded file
    await page.getByRole("button", { name: `assets_${suf}.xlsx` }).click();
    await expect(page.getByTestId("file-exchange-panel")).toBeVisible();

    // 1. Archive-only path (zh-CN)
    await page.getByTestId("exchange-archive-only-btn").click();
    await expect(page.getByTestId("exchange-policy-summary")).toContainText("uploader_and_admin");
    await runAxe(page);

    // 2. Open in Workbook copy path
    await page.getByTestId("exchange-open-workbook-btn").click();
    await expect(page.getByTestId("exchange-opened-wb-uid")).toBeVisible();
    const openedWbUid = (await page.getByTestId("exchange-opened-wb-uid").textContent())?.trim();
    expect(openedWbUid).toMatch(/^wb_/);

    // 3. Create Table Import Session -> verify zero tables created -> cancel -> verify cancelled & zero tables
    await page.getByTestId("exchange-import-target-input").fill(`AssetsTable_${suf}`);
    await page.getByTestId("exchange-create-import-session-btn").click();
    await expect(page.getByTestId("exchange-import-session-status")).toContainText("draft");

    const tblsBefore = await (
      await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tables`)
    ).json();
    expect(tblsBefore.tables.length).toBe(0);

    await page.getByTestId("exchange-cancel-import-session-btn").click();
    await expect(page.getByTestId("exchange-import-session-status")).toContainText("cancelled");

    const tblsAfter = await (
      await page.request.get(`${BASE}/api/v1/projects/${projectUid}/tables`)
    ).json();
    expect(tblsAfter.tables.length).toBe(0);

    // 4. Switch to English via UI avatar menu and verify live bilingual UI & axe-core 0 violations
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("exchange-archive-only-btn")).toContainText("Archive Original Only");
    await expect(page.getByTestId("exchange-open-workbook-btn")).toContainText("Open in Workbook");
    await runAxe(page);

    // 5. Verify editor (non-uploader, non-admin) is denied original download
    const filesJson = await (
      await page.request.get(`${BASE}/api/v1/projects/${projectUid}/files`)
    ).json();
    const fileUid = filesJson.files[0].file_uid as string;

    const edCtx = await browser.newContext();
    await edCtx.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: editorUser, password: "EditorPassword123!" },
      headers: { origin },
    });
    const edDl = await edCtx.request.get(
      `${BASE}/api/v1/projects/${projectUid}/files/${fileUid}/download`,
    );
    expect(edDl.status()).toBe(403);
    const edWb = await edCtx.request.get(
      `${BASE}/api/v1/projects/${projectUid}/workbooks/${openedWbUid}`,
    );
    expect(edWb.status()).toBe(403);
    await edCtx.close();
    await ctx.close();
  });
});
