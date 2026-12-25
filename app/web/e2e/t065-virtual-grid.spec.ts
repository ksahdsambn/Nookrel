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

test.describe("T065 Custom 2D Row+Column Virtual Grid", () => {
  test("verifies 42x520 bounded 2D DOM & LRU page cache, stable selection across scroll, keyboard/IME/readonly guards, fullscreen, bilingual switch, zero workbook chunks & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();

    // Track all network requests to assert zero workbook module is ever loaded
    const requestedUrls: string[] = [];
    page.on("request", (req) => {
      requestedUrls.push(req.url());
    });

    // 1. Setup & login
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T065 Team",
          admin_username: "admin65",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin65", password: "AdminPassword123!" },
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
      data: { name: "T065 虚拟网格项目" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    // 2. Seed table with 42 columns (primary text + auto_number + created_at + 39 text/integer cols)
    const fieldInputs: Array<{ name: string; field_type: string; is_primary?: boolean }> = [
      { name: "标题", field_type: "text", is_primary: true },
      { name: "自动编号", field_type: "auto_number" },
      { name: "创建时间", field_type: "created_at" },
    ];
    for (let i = 1; i <= 39; i += 1) {
      if (i % 2 === 1) {
        fieldInputs.push({ name: `备注列${i}`, field_type: "text" });
      } else {
        fieldInputs.push({ name: `数量列${i}`, field_type: "integer" });
      }
    }
    expect(fieldInputs.length).toBe(42);

    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { name: "大规模虚拟网格表", fields: fieldInputs },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const schemaVer = tblJson.table.schema_version as number;
    const fields = tblJson.table.fields as Array<{
      field_uid: string;
      name: string;
      field_type: string;
    }>;
    expect(fields.length).toBe(42);

    const fPrimary = fields[0]!.field_uid;
    const fAuto = fields[1]!.field_uid;
    const fCreatedAt = fields[2]!.field_uid;
    const fText1 = fields[3]!.field_uid; // 备注列1 (editable text)
    const fInt2 = fields[4]!.field_uid; // 数量列2 (editable integer)
    const fCol35 = fields[35]!.field_uid;

    // Seed 520 records via 3 fast batch requests (180 + 180 + 160)
    const allRecUids: string[] = [];
    const batchSizes = [180, 180, 160];
    let globalIdx = 0;
    for (const batchSize of batchSizes) {
      const items = [];
      for (let j = 0; j < batchSize; j += 1) {
        const rowNum = globalIdx + 1;
        items.push({
          op: "create",
          values: {
            [fPrimary]: `记录-${String(rowNum).padStart(4, "0")}`,
            [fText1]: `初始备注-${rowNum}`,
            [fInt2]: rowNum * 10,
            [fCol35]: `远端列-${rowNum}`,
          },
        });
        globalIdx += 1;
      }
      const bResp = await page.request.post(
        `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/batch`,
        {
          headers: { origin, "x-csrf-token": csrf },
          data: { expected_schema_version: schemaVer, items },
        },
      );
      expect(bResp.status()).toBe(200);
      const bJson = await bResp.json();
      for (const rec of bJson.batch.created as Array<{ record_uid: string }>) {
        allRecUids.push(rec.record_uid);
      }
    }
    expect(allRecUids.length).toBe(520);

    // 3. Open table workspace and load all 520 rows via paginated loader
    await page.goto(`${BASE}/projects/${puid}/tables`);
    const grid = page.getByTestId("virtual-table-grid");
    const viewport = page.getByTestId("grid-viewport");
    await expect(grid).toBeVisible();
    await expect(viewport).toBeVisible();

    const loadMoreBtn = page.getByTestId("grid-load-more-btn");
    for (let step = 0; step < 15; step += 1) {
      const loaded = Number(await grid.getAttribute("data-total-rows"));
      if (loaded >= 520) break;
      if (await loadMoreBtn.isVisible()) {
        await expect(loadMoreBtn).toBeEnabled();
        await loadMoreBtn.click();
        await expect
          .poll(async () => Number(await grid.getAttribute("data-total-rows")))
          .toBeGreaterThan(loaded);
      } else {
        break;
      }
    }

    // Assert bounded 2D DOM & LRU page cache at top-left
    const assertBoundedDom = async () => {
      const totalRows = Number(await grid.getAttribute("data-total-rows"));
      const renderedRowsAttr = Number(await grid.getAttribute("data-rendered-rows"));
      const renderedCellsAttr = Number(await grid.getAttribute("data-rendered-cells"));
      const cachedPagesAttr = Number(await grid.getAttribute("data-cached-pages"));

      expect(totalRows).toBe(520);
      expect(renderedRowsAttr).toBeGreaterThan(0);
      expect(renderedRowsAttr).toBeLessThanOrEqual(48);
      expect(renderedCellsAttr).toBeGreaterThan(0);
      expect(renderedCellsAttr).toBeLessThanOrEqual(600);
      expect(cachedPagesAttr).toBeGreaterThan(0);
      expect(cachedPagesAttr).toBeLessThanOrEqual(10);

      const domRows = await viewport.locator('[role="row"][data-testid^="grid-row-"]').count();
      const domCells = await viewport.locator('[data-testid^="grid-cell-"]').count();
      expect(domRows).toBeLessThanOrEqual(48);
      expect(domCells).toBeLessThanOrEqual(600);
    };

    await assertBoundedDom();

    // 4. Scroll vertically to row 450 & horizontally to col 35 -> re-assert bounded DOM
    await viewport.evaluate((el) => {
      const sampleRow = el.querySelector<HTMLElement>('[data-testid^="grid-row-"]');
      const rowH = sampleRow?.offsetHeight || 36;
      const sampleCell = el.querySelector<HTMLElement>('[data-testid^="grid-cell-"]');
      const colW = sampleCell?.offsetWidth || 168;
      el.scrollTop = Math.max(0, 446 * rowH);
      el.scrollLeft = Math.max(0, 34 * colW);
      el.dispatchEvent(new Event("scroll"));
    });
    const farCell = page.getByTestId(`grid-cell-${allRecUids[450]}-${fCol35}`);
    await expect(farCell).toBeVisible();
    await expect(farCell).toHaveText("远端列-451");
    await assertBoundedDom();

    // Scroll back to top-left
    await viewport.evaluate((el) => {
      el.scrollTop = 0;
      el.scrollLeft = 0;
      el.dispatchEvent(new Event("scroll"));
    });
    await expect(page.getByTestId(`grid-cell-${allRecUids[2]}-${fCreatedAt}`)).toBeVisible();

    // 5. Contiguous + multi-range selection surviving cross-screen scroll (unmount/remount)
    const rec2 = allRecUids[2]!;
    const rec3 = allRecUids[3]!;
    const rec4 = allRecUids[4]!;
    const rec6 = allRecUids[6]!;

    await page.getByTestId(`grid-cell-${rec2}-${fCreatedAt}`).click();
    await page.getByTestId(`grid-cell-${rec4}-${fText1}`).click({ modifiers: ["Shift"] });
    await page.getByTestId(`grid-cell-${rec6}-${fAuto}`).click({ modifiers: ["Control"] });

    const expectedSelectedCells: Array<[string, string]> = [
      [rec2, fCreatedAt],
      [rec2, fText1],
      [rec3, fCreatedAt],
      [rec3, fText1],
      [rec4, fCreatedAt],
      [rec4, fText1],
      [rec6, fAuto],
    ];
    for (const [r, f] of expectedSelectedCells) {
      await expect(page.getByTestId(`grid-cell-${r}-${f}`)).toHaveAttribute(
        "aria-selected",
        "true",
      );
    }

    // Scroll down 400 rows so selected rows are unmounted from DOM
    await viewport.evaluate((el) => {
      el.scrollTop = 400 * 40;
      el.dispatchEvent(new Event("scroll"));
    });
    await expect(page.getByTestId(`grid-cell-${rec2}-${fCreatedAt}`)).toHaveCount(0);

    // Scroll back to top -> exact same record_uid + field_uid cells remain selected
    await viewport.evaluate((el) => {
      el.scrollTop = 0;
      el.scrollLeft = 0;
      el.dispatchEvent(new Event("scroll"));
    });
    for (const [r, f] of expectedSelectedCells) {
      await expect(page.getByTestId(`grid-cell-${r}-${f}`)).toHaveAttribute(
        "aria-selected",
        "true",
      );
    }
    await expect(page.getByTestId(`grid-cell-${allRecUids[1]}-${fAuto}`)).toHaveAttribute(
      "aria-selected",
      "false",
    );

    // Whole-row header click
    await page.getByTestId(`grid-row-header-${rec2}`).click();
    await expect(page.getByTestId(`grid-row-header-${rec2}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByTestId(`grid-cell-${rec2}-${fPrimary}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByTestId(`grid-cell-${rec2}-${fText1}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByTestId(`grid-cell-${rec4}-${fPrimary}`)).toHaveAttribute(
      "aria-selected",
      "false",
    );

    // Whole-column header click
    await page.getByTestId(`grid-col-header-${fText1}`).click();
    await expect(page.getByTestId(`grid-col-header-${fText1}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByTestId(`grid-cell-${rec2}-${fText1}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByTestId(`grid-cell-${rec4}-${fText1}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByTestId(`grid-cell-${rec2}-${fPrimary}`)).toHaveAttribute(
      "aria-selected",
      "false",
    );

    // 6. Keyboard navigation, readonly cell protection, Enter/Escape & Chinese IME guard
    const rec0 = allRecUids[0]!;
    const rec1 = allRecUids[1]!;
    await page.getByTestId(`grid-cell-${rec0}-${fPrimary}`).click();
    await page.keyboard.press("ArrowDown");
    await expect(page.getByTestId(`grid-cell-${rec1}-${fPrimary}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );

    // ArrowRight onto auto_number readonly cell
    await page.keyboard.press("ArrowRight");
    const autoCell = page.getByTestId(`grid-cell-${rec1}-${fAuto}`);
    await expect(autoCell).toHaveAttribute("aria-selected", "true");
    await expect(autoCell).toHaveAttribute("aria-readonly", "true");
    const autoValBefore = (await autoCell.innerText()).trim();

    // Typing / Enter on readonly cell must NOT open editor or mutate value
    await page.keyboard.press("Enter");
    await expect(page.getByTestId(`grid-editor-${rec1}-${fAuto}`)).toHaveCount(0);
    await expect(page.getByTestId("grid-notice")).toBeVisible();
    await page.keyboard.type("999");
    await expect(page.getByTestId(`grid-editor-${rec1}-${fAuto}`)).toHaveCount(0);
    await expect(autoCell).toHaveText(autoValBefore);

    // Tab -> fCreatedAt -> Tab -> fText1, then Shift+Tab & Tab back to fText1
    await page.keyboard.press("Tab");
    await expect(page.getByTestId(`grid-cell-${rec1}-${fCreatedAt}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await page.keyboard.press("Tab");
    const editTargetCell = page.getByTestId(`grid-cell-${rec1}-${fText1}`);
    await expect(editTargetCell).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Shift+Tab");
    await expect(page.getByTestId(`grid-cell-${rec1}-${fCreatedAt}`)).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await page.keyboard.press("Tab");
    await expect(editTargetCell).toHaveAttribute("aria-selected", "true");

    // Enter to edit -> Escape cancels without saving
    const originalText = (await editTargetCell.innerText()).trim();
    await page.keyboard.press("Enter");
    const editor = page.getByTestId(`grid-editor-${rec1}-${fText1}`);
    await expect(editor).toBeVisible();
    await editor.fill("取消前临时文本");
    await page.keyboard.press("Escape");
    await expect(editor).toHaveCount(0);
    await expect(editTargetCell).toHaveText(originalText);

    // Chinese IME Guard: compositionstart -> Enter does NOT commit -> fill -> compositionend -> Enter commits
    await page.keyboard.press("Enter");
    await expect(editor).toBeVisible();
    await editor.evaluate((el) => {
      el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "zw" }));
    });
    await editor.evaluate((el) => {
      el.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }),
      );
    });
    // Editor MUST still be open during IME composition!
    await expect(editor).toBeVisible();

    const imeValue = "中文虚拟网格输入";
    await editor.fill(imeValue);
    await editor.evaluate((el, val) => {
      el.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: val }));
    }, imeValue);

    const commitPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    await editor.press("Enter");
    const commitRes = await commitPromise;
    expect(commitRes.status()).toBe(200);
    await expect(editor).toHaveCount(0);
    await expect(editTargetCell).toHaveText(imeValue);

    // Run axe-core in zh-CN before switching locale
    await runAxe(page);

    // 7. Fullscreen toggle & in-place scroll restoration
    await viewport.evaluate((el) => {
      el.scrollTop = 240;
      el.scrollLeft = 160;
      el.dispatchEvent(new Event("scroll"));
    });
    await expect.poll(async () => viewport.evaluate((el) => el.scrollTop)).toBe(240);

    const fullscreenBtn = page.getByTestId("grid-fullscreen-btn");
    await expect(fullscreenBtn).toHaveText("全屏编辑");
    await fullscreenBtn.click();
    await expect(grid).toHaveAttribute("data-fullscreen", "true");
    await expect(fullscreenBtn).toHaveText("退出全屏");

    await fullscreenBtn.click();
    await expect(grid).toHaveAttribute("data-fullscreen", "false");
    await expect
      .poll(async () => viewport.evaluate((el) => Math.abs(el.scrollTop - 240)))
      .toBeLessThanOrEqual(4);
    await expect
      .poll(async () => viewport.evaluate((el) => Math.abs(el.scrollLeft - 160)))
      .toBeLessThanOrEqual(4);

    // 8. Bilingual switch zh-CN -> en: UI chrome switches, Chinese user data stays unchanged
    await viewport.evaluate((el) => {
      el.scrollTop = 0;
      el.scrollLeft = 0;
      el.dispatchEvent(new Event("scroll"));
    });
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(fullscreenBtn).toHaveText("Fullscreen");
    await expect(page.getByTestId("grid-add-row-btn")).toHaveText(/Add Row|Click to add a row/i);
    await expect(page.getByTestId(`grid-cell-${rec1}-${fText1}`)).toHaveText(imeValue);

    // Reload to verify server persistence of Chinese IME commit + English locale
    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId("grid-fullscreen-btn")).toHaveText("Fullscreen");
    await expect(page.getByTestId(`grid-cell-${rec1}-${fText1}`)).toHaveText(imeValue);

    // Run axe-core in en
    await runAxe(page);

    // 9. Assert zero workbook chunks or modules were ever requested
    const workbookReqs = requestedUrls.filter(
      (u) => !/\/api\/v1\//.test(u) && /workbook|spreadsheet|excel|xlsx|sheetjs|\.wasm/i.test(u),
    );
    expect(workbookReqs).toEqual([]);

    await ctx.close();
  });
});
