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

interface SeededRecord {
  record_uid: string;
  version: number;
  values: Record<string, unknown>;
}

async function fetchRecordsMap(
  page: import("@playwright/test").Page,
  puid: string,
  tuid: string,
): Promise<Map<string, SeededRecord>> {
  const resp = await page.request.get(
    `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records?limit=50`,
  );
  expect(resp.status()).toBe(200);
  const data = (await resp.json()) as { records: SeededRecord[] };
  return new Map(data.records.map((r) => [r.record_uid, r]));
}

test.describe("T066 Grid Clipboard, Paste Precheck, Drag Fill, Batch Clear, Find/Replace & Undo/Redo", () => {
  test("verifies copy/cut, 4-issue rectangular paste precheck + cancel zero-write + inline fix + commit, undo/redo, linear drag fill, batch clear, find/replace, bilingual switch & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();

    // 1. Setup & login
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T066 Team",
          admin_username: "admin66",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin66", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    // Ensure zh-CN locale at start
    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { locale: "zh-CN" },
    });

    // Create project
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { name: "T066 网格剪贴板与撤销项目" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    // Seed table with: name (text, unique, primary), qty (integer, required), note (text), code (auto_number readonly)
    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        name: "T066 剪贴板与批量操作表",
        fields: [
          { name: "名称", field_type: "text", is_primary: true, is_unique: true },
          { name: "数量", field_type: "integer", is_required: true },
          { name: "备注", field_type: "text" },
          { name: "编号", field_type: "auto_number", config: { prefix: "ALPHA-" } },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    let schemaVer = tblJson.table.schema_version as number;
    const fields = tblJson.table.fields as Array<{
      field_uid: string;
      name: string;
      field_type: string;
      is_unique: boolean;
      is_required: boolean;
    }>;
    expect(fields.length).toBe(4);

    const fName = fields[0]!.field_uid;
    const fQty = fields[1]!.field_uid;
    const fNote = fields[2]!.field_uid;
    const fCode = fields[3]!.field_uid;

    // Ensure unique/required flags are enforced on the server even if table creation defaults them
    if (!fields[0]!.is_unique) {
      const p1 = await page.request.patch(
        `${BASE}/api/v1/projects/${puid}/tables/${tuid}/fields/${fName}`,
        {
          headers: { origin, "x-csrf-token": csrf },
          data: { is_unique: true, expected_schema_version: schemaVer },
        },
      );
      expect(p1.status()).toBe(200);
      schemaVer = (await p1.json()).table?.schema_version ?? schemaVer + 1;
    }
    if (!fields[1]!.is_required) {
      const p2 = await page.request.patch(
        `${BASE}/api/v1/projects/${puid}/tables/${tuid}/fields/${fQty}`,
        {
          headers: { origin, "x-csrf-token": csrf },
          data: { is_required: true, expected_schema_version: schemaVer },
        },
      );
      expect(p2.status()).toBe(200);
      schemaVer = (await p2.json()).table?.schema_version ?? schemaVer + 1;
    }

    // Seed 4 initial rows
    const batchResp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/batch`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          expected_schema_version: schemaVer,
          items: [
            { op: "create", values: { [fName]: "Alpha", [fQty]: 10, [fNote]: "alpha-1" } },
            { op: "create", values: { [fName]: "Beta", [fQty]: 20, [fNote]: "alpha-2" } },
            { op: "create", values: { [fName]: "Gamma", [fQty]: 30, [fNote]: "note-3" } },
            { op: "create", values: { [fName]: "Delta", [fQty]: 40, [fNote]: "note-4" } },
          ],
        },
      },
    );
    expect(batchResp.status()).toBe(200);
    const created = (await batchResp.json()).batch.created as SeededRecord[];
    expect(created.length).toBe(4);
    const [r0, r1, r2, r3] = created.map((r) => r.record_uid) as [string, string, string, string];

    const cell = (recUid: string, fieldUid: string) =>
      page.getByTestId(`grid-cell-${recUid}-${fieldUid}`);

    // Open tables workspace
    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(cell(r0, fName)).toHaveText("Alpha");
    await expect(cell(r3, fQty)).toHaveText("40");

    const code0Before = (await cell(r0, fCode).innerText()).trim();
    const code1Before = (await cell(r1, fCode).innerText()).trim();
    const code2Before = (await cell(r2, fCode).innerText()).trim();
    const code3Before = (await cell(r3, fCode).innerText()).trim();
    expect(code0Before).toContain("ALPHA-");

    // -------------------------------------------------------------------------
    // Test 1: Copy 2x2 range & Cut editable cell -> cleared & Undo restores it
    // -------------------------------------------------------------------------
    await cell(r0, fName).click();
    await cell(r1, fQty).click({ modifiers: ["Shift"] });
    await page.getByTestId("grid-copy-btn").click();
    await expect(page.getByTestId("grid-notice")).toBeVisible();

    // Open Paste modal to verify copied 2x2 TSV matches visible column order
    await page.getByTestId("grid-paste-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toBeVisible();
    await expect(page.getByTestId("grid-paste-textarea")).toHaveValue("Alpha\t10\nBeta\t20");
    await page.getByTestId("grid-paste-cancel-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toHaveCount(0);

    // Cut editable cell r2/fNote -> cleared, then Undo restores "note-3"
    await cell(r2, fNote).click();
    const cutBatchPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-cut-btn").click();
    expect((await cutBatchPromise).status()).toBe(200);
    await expect(cell(r2, fNote)).toHaveText("");

    const undoCutPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-undo-btn").click();
    expect((await undoCutPromise).status()).toBe(200);
    await expect(cell(r2, fNote)).toHaveText("note-3");

    // -------------------------------------------------------------------------
    // Test 2: Rectangular Paste Precheck with ALL 4 issues + Cancel = 0 writes
    // -------------------------------------------------------------------------
    const fourIssueTsv = "Beta\tabc\tpasted-note\t999\textra";
    await cell(r0, fName).click();
    await page.getByTestId("grid-paste-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toBeVisible();
    await page.getByTestId("grid-paste-textarea").fill(fourIssueTsv);

    // Verify all 4 issue categories appear in precheck modal
    await expect(page.getByTestId("paste-issue-0-0")).toHaveAttribute(
      "data-issue-category",
      "duplicate",
    );
    await expect(page.getByTestId("paste-issue-0-1")).toHaveAttribute(
      "data-issue-category",
      "invalid",
    );
    await expect(page.getByTestId("paste-issue-0-3")).toHaveAttribute(
      "data-issue-category",
      "readonly",
    );
    await expect(page.getByTestId("paste-issue-0-4")).toHaveAttribute(
      "data-issue-category",
      "out_of_range",
    );
    await expect(page.getByTestId("grid-paste-commit-btn")).toBeDisabled();

    // Accessibility check while Paste Precheck Modal is open (zh-CN)
    await runAxe(page);

    // Track batch writes during Cancel -> must be ZERO
    let cancelBatchRequests = 0;
    const onReq = (req: import("@playwright/test").Request) => {
      if (req.url().includes("/records/batch") && req.method() === "POST") {
        cancelBatchRequests += 1;
      }
    };
    page.on("request", onReq);
    await page.getByTestId("grid-paste-cancel-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toHaveCount(0);
    page.off("request", onReq);
    expect(cancelBatchRequests).toBe(0);

    // Reload page -> verify ZERO writes occurred
    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(cell(r0, fName)).toHaveText("Alpha");
    await expect(cell(r0, fQty)).toHaveText("10");
    await expect(cell(r0, fNote)).toHaveText("alpha-1");
    await expect(cell(r0, fCode)).toHaveText(code0Before);

    // -------------------------------------------------------------------------
    // Test 3: Re-open Paste Precheck, inline fix duplicate & invalid, skip readonly/out-of-range, Commit
    // -------------------------------------------------------------------------
    await cell(r0, fName).click();
    await page.getByTestId("grid-paste-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toBeVisible();
    await page.getByTestId("grid-paste-textarea").fill(fourIssueTsv);

    await expect(page.getByTestId("paste-issue-0-0")).toBeVisible();
    await expect(page.getByTestId("paste-issue-0-1")).toBeVisible();
    await expect(page.getByTestId("grid-paste-commit-btn")).toBeDisabled();

    // Fix "Beta" -> "Alpha-Fixed" character-by-character via click+fill/type to verify input stays mounted!
    const fixNameInput = page.getByTestId("paste-fix-0-0");
    await fixNameInput.click();
    await fixNameInput.fill("");
    await fixNameInput.pressSequentially("Alpha-Fixed");
    await expect(page.getByTestId("paste-issue-0-0")).toHaveCount(0);
    await expect(page.getByTestId("paste-resolved-0-0")).toBeVisible();

    // Fix "abc" -> "15" character-by-character to verify numeric input stays mounted after first digit!
    const fixQtyInput = page.getByTestId("paste-fix-0-1");
    await fixQtyInput.click();
    await fixQtyInput.fill("");
    await fixQtyInput.pressSequentially("15");
    await expect(page.getByTestId("paste-issue-0-1")).toHaveCount(0);
    await expect(page.getByTestId("paste-resolved-0-1")).toBeVisible();

    // Readonly + out-of-range remain -> Commit is still disabled until skip-invalid is checked
    await expect(page.getByTestId("paste-issue-0-3")).toBeVisible();
    await expect(page.getByTestId("paste-issue-0-4")).toBeVisible();
    await expect(page.getByTestId("grid-paste-commit-btn")).toBeDisabled();

    await page.getByTestId("grid-paste-skip-invalid-checkbox").check();
    await expect(page.getByTestId("grid-paste-commit-btn")).toBeEnabled();

    const pasteCommitPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-paste-commit-btn").click();
    expect((await pasteCommitPromise).status()).toBe(200);
    await expect(page.getByTestId("grid-paste-modal")).toHaveCount(0);

    await expect(cell(r0, fName)).toHaveText("Alpha-Fixed");
    await expect(cell(r0, fQty)).toHaveText("15");
    await expect(cell(r0, fNote)).toHaveText("pasted-note");
    await expect(cell(r0, fCode)).toHaveText(code0Before);

    // Verify server persistence immediately via API before testing Undo/Redo
    const afterPasteMap = await fetchRecordsMap(page, puid, tuid);
    expect(afterPasteMap.get(r0)?.values[fName]).toBe("Alpha-Fixed");
    expect(afterPasteMap.get(r0)?.values[fQty]).toBe(15);
    expect(afterPasteMap.get(r0)?.values[fNote]).toBe("pasted-note");
    expect(afterPasteMap.get(r0)?.values[fCode]).toBe(code0Before);

    // -------------------------------------------------------------------------
    // Test 4: Undo restores ("Alpha", 10) & persists; Redo re-applies ("Alpha-Fixed", 15) & persists across reload
    // -------------------------------------------------------------------------
    const undoPastePromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-undo-btn").click();
    expect((await undoPastePromise).status()).toBe(200);

    await expect(cell(r0, fName)).toHaveText("Alpha");
    await expect(cell(r0, fQty)).toHaveText("10");
    await expect(cell(r0, fNote)).toHaveText("alpha-1");

    const afterUndoMap = await fetchRecordsMap(page, puid, tuid);
    expect(afterUndoMap.get(r0)?.values[fName]).toBe("Alpha");
    expect(afterUndoMap.get(r0)?.values[fQty]).toBe(10);
    expect(afterUndoMap.get(r0)?.values[fNote]).toBe("alpha-1");

    const redoPastePromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-redo-btn").click();
    expect((await redoPastePromise).status()).toBe(200);

    await expect(cell(r0, fName)).toHaveText("Alpha-Fixed");
    await expect(cell(r0, fQty)).toHaveText("15");
    await expect(cell(r0, fNote)).toHaveText("pasted-note");

    // Full page reload to confirm persisted post-paste/redo values while code stayed untouched
    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(cell(r0, fName)).toHaveText("Alpha-Fixed");
    await expect(cell(r0, fQty)).toHaveText("15");
    await expect(cell(r0, fNote)).toHaveText("pasted-note");
    await expect(cell(r0, fCode)).toHaveText(code0Before);

    // -------------------------------------------------------------------------
    // Test 5: Drag Fill Handle on vertical integers (15, 20 -> 25, 30) persisted & undoable
    // -------------------------------------------------------------------------
    await cell(r0, fQty).click();
    await cell(r1, fQty).click({ modifiers: ["Shift"] });

    const fillHandle = page.getByTestId("grid-fill-handle");
    await expect(fillHandle).toBeVisible();
    const handleBox = await fillHandle.boundingBox();
    const targetRow3Box = await cell(r2, fQty).boundingBox();
    const targetRow4Box = await cell(r3, fQty).boundingBox();
    expect(handleBox).not.toBeNull();
    expect(targetRow3Box).not.toBeNull();
    expect(targetRow4Box).not.toBeNull();

    const fillBatchPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.mouse.move(
      handleBox!.x + handleBox!.width / 2,
      handleBox!.y + handleBox!.height / 2,
    );
    await page.mouse.down();
    await page.mouse.move(
      targetRow3Box!.x + targetRow3Box!.width / 2,
      targetRow3Box!.y + targetRow3Box!.height / 2,
      { steps: 5 },
    );
    await page.mouse.move(
      targetRow4Box!.x + targetRow4Box!.width / 2,
      targetRow4Box!.y + targetRow4Box!.height / 2,
      { steps: 5 },
    );
    await page.mouse.up();
    expect((await fillBatchPromise).status()).toBe(200);

    await expect(cell(r2, fQty)).toHaveText("25");
    await expect(cell(r3, fQty)).toHaveText("30");

    const afterFillMap = await fetchRecordsMap(page, puid, tuid);
    expect(afterFillMap.get(r2)?.values[fQty]).toBe(25);
    expect(afterFillMap.get(r3)?.values[fQty]).toBe(30);

    // Undo drag fill -> restores 30 and 40
    const undoFillPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-undo-btn").click();
    expect((await undoFillPromise).status()).toBe(200);
    await expect(cell(r2, fQty)).toHaveText("30");
    await expect(cell(r3, fQty)).toHaveText("40");

    // -------------------------------------------------------------------------
    // Test 6: Batch Clear (Delete) on selection containing editable note & readonly code
    // -------------------------------------------------------------------------
    await cell(r1, fNote).click();
    await cell(r1, fCode).click({ modifiers: ["Shift"] });

    const clearBatchPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-viewport").focus();
    await page.keyboard.press("Delete");
    expect((await clearBatchPromise).status()).toBe(200);

    await expect(cell(r1, fNote)).toHaveText("");
    await expect(cell(r1, fCode)).toHaveText(code1Before);

    // Undo restores note
    const undoClearPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-undo-btn").click();
    expect((await undoClearPromise).status()).toBe(200);
    await expect(cell(r1, fNote)).toHaveText("alpha-2");
    await expect(cell(r1, fCode)).toHaveText(code1Before);

    // -------------------------------------------------------------------------
    // Test 7: Find & Replace ("alpha" -> "omega") skips readonly code, updates editable, undoable
    // -------------------------------------------------------------------------
    await page.getByTestId("grid-viewport").focus();
    await page.keyboard.press("Control+h");
    await expect(page.getByTestId("grid-find-panel")).toBeVisible();

    await page.getByTestId("grid-find-input").fill("alpha");
    await page.getByTestId("grid-replace-input").fill("omega");
    await expect(page.getByTestId("grid-find-status")).not.toContainText("无匹配");

    // Run axe-core with Find & Replace panel open (zh-CN)
    await runAxe(page);

    const replaceBatchPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-replace-all-btn").click();
    expect((await replaceBatchPromise).status()).toBe(200);

    await expect(cell(r0, fName)).toHaveText("omega-Fixed");
    await expect(cell(r1, fNote)).toHaveText("omega-2");
    // Readonly auto_number cells ("ALPHA-*") must remain untouched
    await expect(cell(r0, fCode)).toHaveText(code0Before);
    await expect(cell(r1, fCode)).toHaveText(code1Before);
    await expect(cell(r2, fCode)).toHaveText(code2Before);
    await expect(cell(r3, fCode)).toHaveText(code3Before);

    // Undo restores previous values
    const undoReplacePromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await page.getByTestId("grid-undo-btn").click();
    expect((await undoReplacePromise).status()).toBe(200);
    await expect(cell(r0, fName)).toHaveText("Alpha-Fixed");
    await expect(cell(r1, fNote)).toHaveText("alpha-2");

    // -------------------------------------------------------------------------
    // Test 8: Bilingual switch (zh-CN <-> en via tool-avatar) & axe-core on grid + paste/find modals
    // -------------------------------------------------------------------------
    await expect(page.getByTestId("grid-undo-btn")).toHaveText("撤销");
    await expect(page.getByTestId("grid-redo-btn")).toHaveText("重做");
    await expect(page.getByTestId("grid-paste-btn").first()).toHaveText("粘贴");
    await expect(page.getByTestId("grid-find-btn")).toHaveText("查找替换");

    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();

    await expect(page.getByTestId("grid-undo-btn")).toHaveText("Undo");
    await expect(page.getByTestId("grid-redo-btn")).toHaveText("Redo");
    await expect(page.getByTestId("grid-paste-btn").first()).toHaveText("Paste");
    await expect(page.getByTestId("grid-clear-btn")).toHaveText("Clear Selection");
    await expect(page.getByTestId("grid-find-btn")).toHaveText("Find & Replace");
    await expect(cell(r0, fName)).toHaveText("Alpha-Fixed");

    // Run axe-core in English with Find panel open
    await runAxe(page);

    // Open Paste modal in English & run axe-core
    await page.getByTestId("grid-paste-btn").first().click();
    await expect(page.getByTestId("grid-paste-modal")).toBeVisible();
    await expect(page.getByTestId("grid-paste-modal")).toContainText("Rectangular Paste Precheck");
    await runAxe(page);
    await page.getByTestId("grid-paste-cancel-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toHaveCount(0);

    // Switch back to zh-CN
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "简体中文" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.getByTestId("grid-find-btn")).toHaveText("查找替换");

    await ctx.close();
  });
});
