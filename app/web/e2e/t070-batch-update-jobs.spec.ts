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

function parseRfc4180Csv(text: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = "";
  let inQuotes = false;
  let i = 0;

  // Strip optional UTF-8 BOM
  const src = text.startsWith("\uFEFF") ? text.slice(1) : text;

  while (i < src.length) {
    const ch = src[i]!;
    if (inQuotes) {
      if (ch === '"') {
        if (src[i + 1] === '"') {
          cell += '"';
          i += 2;
        } else {
          inQuotes = false;
          i += 1;
        }
      } else {
        cell += ch;
        i += 1;
      }
    } else if (ch === '"') {
      inQuotes = true;
      i += 1;
    } else if (ch === ",") {
      row.push(cell);
      cell = "";
      i += 1;
    } else if (ch === "\r" && src[i + 1] === "\n") {
      row.push(cell);
      rows.push(row);
      row = [];
      cell = "";
      i += 2;
    } else if (ch === "\n") {
      row.push(cell);
      rows.push(row);
      row = [];
      cell = "";
      i += 1;
    } else {
      cell += ch;
      i += 1;
    }
  }
  if (cell.length > 0 || row.length > 0) {
    row.push(cell);
    rows.push(row);
  }
  return rows.filter((r) => !(r.length === 1 && r[0] === ""));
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

test.describe("T070 Frozen-Snapshot Batch Update, Diff Preview, Error CSV & Retry-Failed-Only", () => {
  test("verifies frozen-snapshot all_filtered preview/commit, concurrent conflict, formula-safe errors.csv, retry-failed-only, selected scope, bilingual UI & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);
    const ctx = await browser.newContext({
      viewport: { width: 1280, height: 860 },
      acceptDownloads: true,
    });
    const page = await ctx.newPage();

    // 1. Setup & login
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T070 Team",
          admin_username: "admin70",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin70", password: "AdminPassword123!" },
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
      data: { name: `T070 批量更新快照项目-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    // Seed table with title (text), region (single_select: East/West), status (status: todo/done), note (text)
    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        name: `T070 批量任务表-${suf}`,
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
    const fRegion = fields[1]!.field_uid;
    const fStatus = fields[2]!.field_uid;
    const fNote = fields[3]!.field_uid;

    const regionOpts = fields[1]!.config?.options ?? [];
    const statusOpts = fields[2]!.config?.options ?? [];
    const optEast = regionOpts.find((o) => o.label === "East")!.id;
    const optWest = regionOpts.find((o) => o.label === "West")!.id;
    const optTodo = statusOpts.find((o) => o.label === "todo")!.id;
    const optDone = statusOpts.find((o) => o.label === "done")!.id;
    expect(optEast).toBeTruthy();
    expect(optWest).toBeTruthy();
    expect(optTodo).toBeTruthy();
    expect(optDone).toBeTruthy();

    // Seed 4 records: 3 in East (R2 has spreadsheet formula title), 1 in West
    const r2FormulaTitle = '=HYPERLINK("http://x","East-2")';
    const seedResp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/batch`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          expected_schema_version: schemaVer,
          items: [
            {
              op: "create",
              values: {
                [fTitle]: "East-1",
                [fRegion]: optEast,
                [fStatus]: optTodo,
                [fNote]: "Orig-1",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: r2FormulaTitle,
                [fRegion]: optEast,
                [fStatus]: optTodo,
                [fNote]: "Orig-2",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "East-3",
                [fRegion]: optEast,
                [fStatus]: optDone,
                [fNote]: "Orig-3",
              },
            },
            {
              op: "create",
              values: {
                [fTitle]: "West-1",
                [fRegion]: optWest,
                [fStatus]: optTodo,
                [fNote]: "Orig-West",
              },
            },
          ],
        },
      },
    );
    expect(seedResp.status()).toBe(200);
    const created = (await seedResp.json()).batch.created as ApiRecordItem[];
    expect(created.length).toBe(4);
    const r1Uid = created[0]!.record_uid;
    const r2Uid = created[1]!.record_uid;
    const r3Uid = created[2]!.record_uid;
    const w1Uid = created[3]!.record_uid;

    // 2. Open tables workspace & apply filter region == East
    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId("filter-sort-group-bar")).toBeVisible();
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(4);

    await page.getByTestId("toggle-filter-panel").click();
    await page.getByTestId("filter-add-cond-root").click();
    await page.getByTestId("filter-cond-field-0").selectOption(fRegion);
    await page.getByTestId("filter-cond-op-0").selectOption("eq");
    await page.getByTestId("filter-cond-value-0").selectOption(optEast);

    const filterQueryPromise = page.waitForResponse(
      (res) => res.url().includes("/records/query") && res.request().method() === "POST",
    );
    await page.getByTestId("query-apply-btn").click();
    expect((await filterQueryPromise).status()).toBe(200);

    await expect
      .poll(async () => (await getVisibleGridRowUids(page)).sort())
      .toEqual([r1Uid, r2Uid, r3Uid].sort());

    // 3. Open BatchUpdateModal, choose all_filtered, set note = "Batch-Updated", click Preview
    await page.getByTestId("table-batch-update-btn").click();
    await expect(page.getByTestId("batch-update-modal")).toBeVisible();
    await runAxe(page);

    await page.getByTestId("batch-scope-select").selectOption("all_filtered");
    await page.getByTestId("batch-field-select").selectOption(fNote);
    await page.getByTestId("batch-value-input").fill("Batch-Updated");

    const previewRespPromise = page.waitForResponse(
      (res) => res.url().includes("/batch-jobs/preview") && res.request().method() === "POST",
    );
    await page.getByTestId("batch-preview-btn").click();
    expect((await previewRespPromise).status()).toBeLessThan(300);

    // Verify frozen diff list shows exactly 3 rows (R1, R2, R3) with before -> after diffs
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-total", "3");
    await expect(page.getByTestId("batch-diff-table").locator("tbody tr")).toHaveCount(3);
    await expect(page.getByTestId(`batch-item-row-${r1Uid}`)).toBeVisible();
    await expect(page.getByTestId(`batch-item-row-${r2Uid}`)).toBeVisible();
    await expect(page.getByTestId(`batch-item-row-${r3Uid}`)).toBeVisible();
    await expect(page.getByTestId(`batch-item-diff-${r1Uid}`)).toContainText("Orig-1");
    await expect(page.getByTestId(`batch-item-diff-${r1Uid}`)).toContainText("Batch-Updated");
    await expect(page.getByTestId(`batch-item-diff-${r2Uid}`)).toContainText("Orig-2");
    await expect(page.getByTestId(`batch-item-diff-${r2Uid}`)).toContainText("Batch-Updated");
    await expect(page.getByTestId(`batch-item-diff-${r3Uid}`)).toContainText("Orig-3");
    await expect(page.getByTestId(`batch-item-diff-${r3Uid}`)).toContainText("Batch-Updated");
    await expect(page.getByTestId(`batch-item-version-${r1Uid}`)).toContainText("v1");
    await expect(page.getByTestId(`batch-item-version-${r2Uid}`)).toContainText("v1");
    await expect(page.getByTestId(`batch-item-version-${r3Uid}`)).toContainText("v1");

    // 4. AFTER preview, BEFORE commit:
    //    (a) Insert a NEW matching East record R4 (note = "New-After-Preview")
    //    (b) Concurrently update R2 (note = "Concurrent-Edit", bumping R2 v1 -> v2)
    const createR4Resp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          expected_schema_version: schemaVer,
          values: {
            [fTitle]: "East-4-Late",
            [fRegion]: optEast,
            [fStatus]: optTodo,
            [fNote]: "New-After-Preview",
          },
        },
      },
    );
    expect(createR4Resp.status()).toBe(201);
    const r4Uid = (await createR4Resp.json()).record.record_uid as string;
    expect(r4Uid).toBeTruthy();

    const patchR2Resp = await page.request.patch(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/${r2Uid}`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          expected_version: 1,
          expected_schema_version: schemaVer,
          values: {
            [fNote]: "Concurrent-Edit",
          },
        },
      },
    );
    expect(patchR2Resp.status()).toBe(200);
    expect((await patchR2Resp.json()).record.version).toBe(2);

    // 5. Click Commit -> verify UI reports succeeded = 2, failed = 1, RECORD_VERSION_CONFLICT on R2
    const commitRespPromise = page.waitForResponse(
      (res) => res.url().includes("/commit") && res.request().method() === "POST",
    );
    await page.getByTestId("batch-commit-btn").click();
    expect((await commitRespPromise).status()).toBe(200);

    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-total", "3");
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-succeeded", "2");
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-failed", "1");
    await expect(page.getByTestId(`batch-item-row-${r1Uid}`)).toHaveAttribute("data-status", "succeeded");
    await expect(page.getByTestId(`batch-item-row-${r3Uid}`)).toHaveAttribute("data-status", "succeeded");
    await expect(page.getByTestId(`batch-item-row-${r2Uid}`)).toHaveAttribute("data-status", "failed");
    await expect(page.getByTestId(`batch-item-error-code-${r2Uid}`)).toContainText("RECORD_VERSION_CONFLICT");

    // Axe-core check on partial-failed state (zh-CN)
    await runAxe(page);

    // 6. Verify via API after commit:
    //    R4 is STILL "New-After-Preview" (v1, untouched!),
    //    R1 & R3 are "Batch-Updated" (v2),
    //    R2 is "Concurrent-Edit" (v2),
    //    W1 is "Orig-West" (v1).
    const afterCommitMap = await fetchAllRecordsMap(page, puid, tuid);
    expect(afterCommitMap.get(r1Uid)?.values[fNote]).toBe("Batch-Updated");
    expect(afterCommitMap.get(r1Uid)?.version).toBe(2);
    expect(afterCommitMap.get(r3Uid)?.values[fNote]).toBe("Batch-Updated");
    expect(afterCommitMap.get(r3Uid)?.version).toBe(2);
    expect(afterCommitMap.get(r2Uid)?.values[fNote]).toBe("Concurrent-Edit");
    expect(afterCommitMap.get(r2Uid)?.version).toBe(2);
    expect(afterCommitMap.get(r4Uid)?.values[fNote]).toBe("New-After-Preview");
    expect(afterCommitMap.get(r4Uid)?.version).toBe(1);
    expect(afterCommitMap.get(w1Uid)?.values[fNote]).toBe("Orig-West");
    expect(afterCommitMap.get(w1Uid)?.version).toBe(1);

    // 7. Download & verify errors.csv via the modal's download button
    const downloadBtn = page.getByTestId("batch-download-errors-csv");
    await expect(downloadBtn).toBeVisible();
    const csvHref = await downloadBtn.getAttribute("href");
    expect(csvHref).toBeTruthy();
    expect(csvHref!).toContain("/errors.csv");

    const [download] = await Promise.all([
      page.waitForEvent("download"),
      downloadBtn.click(),
    ]);
    const downloadedPath = await download.path();
    expect(downloadedPath).toBeTruthy();
    const csvText = fs.readFileSync(downloadedPath!, "utf8");

    // Verify CSV contains R2 + RECORD_VERSION_CONFLICT, excludes R1/R3/R4/W1, and neutralizes leading `=`
    expect(csvText).toContain(r2Uid);
    expect(csvText).toContain("RECORD_VERSION_CONFLICT");
    expect(csvText).not.toContain(r1Uid);
    expect(csvText).not.toContain(r3Uid);
    expect(csvText).not.toContain(r4Uid);
    expect(csvText).not.toContain(w1Uid);

    const parsedCsv = parseRfc4180Csv(csvText);
    expect(parsedCsv.length).toBe(2); // header + 1 failed row (R2)
    for (const row of parsedCsv.slice(1)) {
      for (const cell of row) {
        expect(
          /^[=+\-@]/.test(cell),
          `CSV cell must neutralize spreadsheet formula prefix: ${JSON.stringify(cell)}`,
        ).toBe(false);
        if (cell.includes("HYPERLINK")) {
          expect(cell.startsWith("'=HYPERLINK")).toBe(true);
        }
      }
    }

    // 8. Click Retry Failed Only -> verify UI reports succeeded = 3, failed = 0
    await expect(page.getByTestId("batch-accept-latest-checkbox")).toBeChecked();
    const retryRespPromise = page.waitForResponse(
      (res) => res.url().includes("/retry-failed") && res.request().method() === "POST",
    );
    await page.getByTestId("batch-retry-failed-btn").click();
    expect((await retryRespPromise).status()).toBe(200);

    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-total", "3");
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-succeeded", "3");
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-failed", "0");
    await expect(page.getByTestId(`batch-item-row-${r2Uid}`)).toHaveAttribute("data-status", "succeeded");
    await expect(page.getByTestId("batch-download-errors-csv")).toHaveCount(0);
    await expect(page.getByTestId("batch-retry-failed-btn")).toHaveCount(0);

    // 9. Verify via API: ONLY R2 bumped to v3 ("Batch-Updated"),
    //    while R1 & R3 stayed at v2 (NEVER re-applied!) and R4 stayed at v1 ("New-After-Preview")!
    const afterRetryMap = await fetchAllRecordsMap(page, puid, tuid);
    expect(afterRetryMap.get(r2Uid)?.values[fNote]).toBe("Batch-Updated");
    expect(afterRetryMap.get(r2Uid)?.version).toBe(3);
    expect(afterRetryMap.get(r1Uid)?.values[fNote]).toBe("Batch-Updated");
    expect(afterRetryMap.get(r1Uid)?.version).toBe(2);
    expect(afterRetryMap.get(r3Uid)?.values[fNote]).toBe("Batch-Updated");
    expect(afterRetryMap.get(r3Uid)?.version).toBe(2);
    expect(afterRetryMap.get(r4Uid)?.values[fNote]).toBe("New-After-Preview");
    expect(afterRetryMap.get(r4Uid)?.version).toBe(1);
    expect(afterRetryMap.get(w1Uid)?.values[fNote]).toBe("Orig-West");
    expect(afterRetryMap.get(w1Uid)?.version).toBe(1);

    // Close modal & reset filter so all 5 rows are visible
    await page.getByTestId("batch-close-btn").click();
    await expect(page.getByTestId("batch-update-modal")).toHaveCount(0);

    await page.getByTestId("query-reset-btn").click();
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(5);

    // 10. Verify `selected` scope works cleanly (select R4 + W1 via grid row headers)
    await page.getByTestId(`grid-row-header-${r4Uid}`).locator(".nk-grid-row-num").click();
    await page
      .getByTestId(`grid-row-header-${w1Uid}`)
      .locator(".nk-grid-row-num")
      .click({ modifiers: ["Control"] });

    await page.getByTestId("table-batch-update-btn").click();
    await expect(page.getByTestId("batch-update-modal")).toBeVisible();
    await page.getByTestId("batch-scope-select").selectOption("selected");
    await page.getByTestId("batch-field-select").selectOption(fStatus);
    await page.getByTestId("batch-value-input").selectOption(optDone);

    const selPreviewPromise = page.waitForResponse(
      (res) => res.url().includes("/batch-jobs/preview") && res.request().method() === "POST",
    );
    await page.getByTestId("batch-preview-btn").click();
    expect((await selPreviewPromise).status()).toBeLessThan(300);
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-total", "2");
    await expect(page.getByTestId(`batch-item-row-${r4Uid}`)).toBeVisible();
    await expect(page.getByTestId(`batch-item-row-${w1Uid}`)).toBeVisible();

    const selCommitPromise = page.waitForResponse(
      (res) => res.url().includes("/commit") && res.request().method() === "POST",
    );
    await page.getByTestId("batch-commit-btn").click();
    expect((await selCommitPromise).status()).toBe(200);
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-succeeded", "2");
    await expect(page.getByTestId("batch-summary")).toHaveAttribute("data-failed", "0");

    const afterSelectedMap = await fetchAllRecordsMap(page, puid, tuid);
    expect(afterSelectedMap.get(r4Uid)?.values[fStatus]).toBe(optDone);
    expect(afterSelectedMap.get(w1Uid)?.values[fStatus]).toBe(optDone);
    expect(afterSelectedMap.get(r1Uid)?.values[fStatus]).toBe(optTodo);

    await page.getByTestId("batch-close-btn").click();
    await expect(page.getByTestId("batch-update-modal")).toHaveCount(0);

    // 11. Bilingual switch (zh-CN <-> en via tool-avatar; close popover after clicking!) & axe-core
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(page.getByTestId("table-batch-update-btn")).toContainText("Batch Update");

    await page.getByTestId("table-batch-update-btn").click();
    await expect(page.getByTestId("batch-update-modal")).toBeVisible();
    await expect(page.getByTestId("batch-update-modal")).toContainText("Batch Update Records");
    await expect(page.getByTestId("batch-preview-btn")).toContainText("Freeze Snapshot");
    await runAxe(page);

    await page.getByTestId("batch-close-btn").click();
    await expect(page.getByTestId("batch-update-modal")).toHaveCount(0);

    // Switch back to zh-CN
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "简体中文" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(page.getByTestId("table-batch-update-btn")).toContainText("批量更新");
    await runAxe(page);

    await ctx.close();
  });
});
