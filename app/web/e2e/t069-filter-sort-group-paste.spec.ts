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

test.describe("T069 Filter Condition Groups, Multi-Level Sort, Nested Grouping & T066xT069 Paste", () => {
  test("verifies nested AND/OR + is_empty + $me + relative_date filters, multi-level sort, 2-level nested groups with currency-segregated totals, filtered+sorted paste safety, bilingual switch & 0 axe violations", async ({
    browser,
  }) => {
    const origin = new URL(BASE).origin;
    const suf = Date.now().toString(36).slice(-5);
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
    const page = await ctx.newPage();

    // 1. Setup & login
    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T069 Team",
          admin_username: "admin69",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin69", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const loginBody = await lr.json();
    const csrf = loginBody.csrf_token as string;

    // Resolve logged-in admin user_uid
    const authStatus = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    const adminUid = (authStatus.user?.user_uid ?? loginBody.user?.user_uid) as string;
    expect(adminUid).toBeTruthy();

    // Ensure zh-CN locale at start
    await page.request.post(`${BASE}/api/v1/auth/locale`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { locale: "zh-CN" },
    });

    // Create project
    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { origin, "x-csrf-token": csrf },
      data: { name: `T069 筛选排序分组项目-${suf}` },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    // Seed table with 8 fields: title, region (single_select), status (status), score (integer),
    // budget (currency), due_date (date), owner (member), note (text)
    const tblResp = await page.request.post(`${BASE}/api/v1/projects/${puid}/tables`, {
      headers: { origin, "x-csrf-token": csrf },
      data: {
        name: `T069 预算与任务台账-${suf}`,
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
          { name: "分数", field_type: "integer" },
          {
            name: "预算",
            field_type: "currency",
            config: { scale: 2, rounding: "half_up", default_currency: "USD" },
          },
          { name: "截止日期", field_type: "date" },
          { name: "负责人", field_type: "member" },
          { name: "备注", field_type: "text" },
        ],
      },
    });
    expect(tblResp.status()).toBe(201);
    const tblJson = await tblResp.json();
    const tuid = tblJson.table.table_uid as string;
    const schemaVer = tblJson.table.schema_version as number;
    const fields = tblJson.table.fields as ApiFieldDef[];
    expect(fields.length).toBe(8);

    const fTitle = fields[0]!.field_uid;
    const fRegion = fields[1]!.field_uid;
    const fStatus = fields[2]!.field_uid;
    const fScore = fields[3]!.field_uid;
    const fBudget = fields[4]!.field_uid;
    const fDueDate = fields[5]!.field_uid;
    const fOwner = fields[6]!.field_uid;
    const fNote = fields[7]!.field_uid;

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

    const todayUtc = new Date().toISOString().slice(0, 10);
    const futureDate = "2099-06-15";
    const pastDate = "2020-01-15";

    interface SeedSpec {
      key: string;
      title: string;
      region: string;
      status: string;
      score: number;
      amount: string;
      currency: "USD" | "CNY";
      dueDate: string;
      owner: string | null;
      note: string | null;
    }

    const seedSpecs: SeedSpec[] = [
      // 6 East rows
      { key: "E1", title: "East-Todo-90", region: optEast, status: optTodo, score: 90, amount: "100", currency: "USD", dueDate: todayUtc, owner: adminUid, note: "east-todo-hi" },
      { key: "E2", title: "East-Todo-50", region: optEast, status: optTodo, score: 50, amount: "200", currency: "CNY", dueDate: futureDate, owner: null, note: "east-todo-mid" },
      { key: "E3", title: "East-Todo-20", region: optEast, status: optTodo, score: 20, amount: "50", currency: "USD", dueDate: pastDate, owner: adminUid, note: null },
      { key: "E4", title: "East-Done-80", region: optEast, status: optDone, score: 80, amount: "300", currency: "CNY", dueDate: futureDate, owner: null, note: null },
      { key: "E5", title: "East-Done-60", region: optEast, status: optDone, score: 60, amount: "40", currency: "USD", dueDate: futureDate, owner: adminUid, note: "east-done-mid" },
      { key: "E6", title: "East-Done-10", region: optEast, status: optDone, score: 10, amount: "150", currency: "CNY", dueDate: pastDate, owner: null, note: "east-done-lo" },
      // 6 West rows
      { key: "W1", title: "West-Todo-95", region: optWest, status: optTodo, score: 95, amount: "500", currency: "USD", dueDate: futureDate, owner: null, note: "west-1" },
      { key: "W2", title: "West-Todo-45", region: optWest, status: optTodo, score: 45, amount: "250", currency: "CNY", dueDate: pastDate, owner: adminUid, note: null },
      { key: "W3", title: "West-Todo-15", region: optWest, status: optTodo, score: 15, amount: "75", currency: "USD", dueDate: futureDate, owner: null, note: "west-3" },
      { key: "W4", title: "West-Done-85", region: optWest, status: optDone, score: 85, amount: "600", currency: "CNY", dueDate: futureDate, owner: null, note: "west-4" },
      { key: "W5", title: "West-Done-55", region: optWest, status: optDone, score: 55, amount: "90", currency: "USD", dueDate: pastDate, owner: null, note: null },
      { key: "W6", title: "West-Done-25", region: optWest, status: optDone, score: 25, amount: "120", currency: "CNY", dueDate: futureDate, owner: null, note: "west-6" },
    ];

    const batchResp = await page.request.post(
      `${BASE}/api/v1/projects/${puid}/tables/${tuid}/records/batch`,
      {
        headers: { origin, "x-csrf-token": csrf },
        data: {
          expected_schema_version: schemaVer,
          items: seedSpecs.map((s) => {
            const values: Record<string, unknown> = {
              [fTitle]: s.title,
              [fRegion]: s.region,
              [fStatus]: s.status,
              [fScore]: s.score,
              [fBudget]: { amount: s.amount, currency: s.currency },
              [fDueDate]: s.dueDate,
            };
            if (s.owner !== null) values[fOwner] = s.owner;
            if (s.note !== null) values[fNote] = s.note;
            return { op: "create", values };
          }),
        },
      },
    );
    expect(batchResp.status()).toBe(200);
    const created = (await batchResp.json()).batch.created as ApiRecordItem[];
    expect(created.length).toBe(12);

    const uidByKey = new Map<string, string>();
    const specByUid = new Map<string, SeedSpec>();
    for (let i = 0; i < seedSpecs.length; i += 1) {
      const spec = seedSpecs[i]!;
      const rec = created[i]!;
      uidByKey.set(spec.key, rec.record_uid);
      specByUid.set(rec.record_uid, spec);
    }

    const waitQuery = () =>
      page.waitForResponse(
        (res) => res.url().includes("/records/query") && res.request().method() === "POST",
      );

    // Open tables workspace
    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect(page.getByTestId("filter-sort-group-bar")).toBeVisible();
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(12);

    // -------------------------------------------------------------------------
    // Test 1: Nested Filter Condition Groups (AND/OR + is_empty) + $me + relative_date
    // -------------------------------------------------------------------------
    await page.getByTestId("toggle-filter-panel").click();
    await expect(page.getByTestId("filter-builder-panel")).toBeVisible();

    // Root logic = AND; add condition 0: region == East
    await page.getByTestId("filter-logic-root").selectOption("and");
    await page.getByTestId("filter-add-cond-root").click();
    await page.getByTestId("filter-cond-field-0").selectOption(fRegion);
    await page.getByTestId("filter-cond-op-0").selectOption("eq");
    await page.getByTestId("filter-cond-value-0").selectOption(optEast);

    // Add nested group at index 1 (auto-defaults to OR when root is AND; assert & select OR)
    await page.getByTestId("filter-add-group-root").click();
    await page.getByTestId("filter-logic-1").selectOption("or");
    // Child condition 1-0: status == todo
    await page.getByTestId("filter-cond-field-1-0").selectOption(fStatus);
    await page.getByTestId("filter-cond-op-1-0").selectOption("eq");
    await page.getByTestId("filter-cond-value-1-0").selectOption(optTodo);
    // Add child condition 1-1: note is_empty
    await page.getByTestId("filter-add-cond-1").click();
    await page.getByTestId("filter-cond-field-1-1").selectOption(fNote);
    await page.getByTestId("filter-cond-op-1-1").selectOption("is_empty");

    const q1 = waitQuery();
    await page.getByTestId("query-apply-btn").click();
    expect((await q1).status()).toBe(200);

    const expectedNestedUids = [
      uidByKey.get("E1")!,
      uidByKey.get("E2")!,
      uidByKey.get("E3")!,
      uidByKey.get("E4")!,
    ].sort();
    await expect
      .poll(async () => (await getVisibleGridRowUids(page)).sort())
      .toEqual(expectedNestedUids);

    // Accessibility check while nested filter builder is open (zh-CN)
    await runAxe(page);

    // Test 1b: is_current_user ($me) filter
    await page.getByTestId("query-reset-btn").click();
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(12);

    await page.getByTestId("filter-add-cond-root").click();
    await page.getByTestId("filter-cond-field-0").selectOption(fOwner);
    await page.getByTestId("filter-cond-op-0").selectOption("is_current_user");
    const qMe = waitQuery();
    await page.getByTestId("query-apply-btn").click();
    expect((await qMe).status()).toBe(200);

    const expectedMeUids = [
      uidByKey.get("E1")!,
      uidByKey.get("E3")!,
      uidByKey.get("E5")!,
      uidByKey.get("W2")!,
    ].sort();
    await expect
      .poll(async () => (await getVisibleGridRowUids(page)).sort())
      .toEqual(expectedMeUids);

    // Test 1c: relative_date (today) filter
    await page.getByTestId("query-reset-btn").click();
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(12);

    await page.getByTestId("filter-add-cond-root").click();
    await page.getByTestId("filter-cond-field-0").selectOption(fDueDate);
    await page.getByTestId("filter-cond-op-0").selectOption("relative_date");
    await page.getByTestId("filter-cond-reldate-0").selectOption("today");
    const qToday = waitQuery();
    await page.getByTestId("query-apply-btn").click();
    expect((await qToday).status()).toBe(200);

    await expect
      .poll(() => getVisibleGridRowUids(page))
      .toEqual([uidByKey.get("E1")!]);

    // -------------------------------------------------------------------------
    // Test 2: Filter (region == East) + Multi-Level Sort (status ASC, score DESC)
    //         + Nested 2-Level Grouping (region -> status) + Currency-Segregated Totals
    // -------------------------------------------------------------------------
    await page.getByTestId("query-reset-btn").click();
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(12);

    // Filter: region == East
    await page.getByTestId("filter-add-cond-root").click();
    await page.getByTestId("filter-cond-field-0").selectOption(fRegion);
    await page.getByTestId("filter-cond-op-0").selectOption("eq");
    await page.getByTestId("filter-cond-value-0").selectOption(optEast);

    // Multi-level sort: status ASC, score DESC
    await page.getByTestId("toggle-sort-panel").click();
    await expect(page.getByTestId("sort-builder-panel")).toBeVisible();
    await page.getByTestId("add-sort-btn").click();
    await page.getByTestId("sort-field-0").selectOption(fStatus);
    await page.getByTestId("sort-dir-0").selectOption("asc");
    await page.getByTestId("add-sort-btn").click();
    await page.getByTestId("sort-field-1").selectOption(fScore);
    await page.getByTestId("sort-dir-1").selectOption("desc");

    // Nested 2-level grouping: region -> status (opened from Tools popover)
    await page.getByTestId("tools-open-group-btn").click();
    await expect(page.getByTestId("group-builder-panel")).toBeVisible();
    await page.getByTestId("add-group-level-btn").click();
    await page.getByTestId("group-field-0").selectOption(fRegion);
    await page.getByTestId("group-dir-0").selectOption("asc");
    await page.getByTestId("add-group-level-btn").click();
    await page.getByTestId("group-field-1").selectOption(fStatus);
    await page.getByTestId("group-dir-1").selectOption("asc");

    const q2 = waitQuery();
    await page.getByTestId("query-apply-btn").click();
    expect((await q2).status()).toBe(200);

    // Compute exact deterministic expected sorted order for East rows (status ASC, score DESC)
    const eastSpecs = seedSpecs.filter((s) => s.region === optEast);
    const expectedEastSortedUids = [...eastSpecs]
      .sort((a, b) => {
        const cmp = a.status.toLowerCase().localeCompare(b.status.toLowerCase());
        if (cmp !== 0) return cmp;
        return b.score - a.score;
      })
      .map((s) => uidByKey.get(s.key)!);

    await expect
      .poll(() => getVisibleGridRowUids(page))
      .toEqual(expectedEastSortedUids);

    // Verify nested 2-level group summary & currency-segregated grand totals
    const groupSummary = page.getByTestId("table-group-summary");
    await expect(groupSummary).toBeVisible();
    await expect(page.getByTestId(`group-count-${optEast}`)).toContainText("6");
    await expect(page.getByTestId(`group-agg-${optEast}-${fScore}`)).toContainText("310");
    await expect(page.getByTestId(`group-agg-${optEast}-${fBudget}-USD`)).toContainText("190");
    await expect(page.getByTestId(`group-agg-${optEast}-${fBudget}-CNY`)).toContainText("650");

    // Level 2 subgroup East -> todo (3 rows: score 90+50+20=160, USD 100+50=150, CNY 200)
    await expect(page.getByTestId(`group-count-${optEast}__${optTodo}`)).toContainText("3");
    await expect(page.getByTestId(`group-agg-${optEast}__${optTodo}-${fScore}`)).toContainText("160");
    await expect(page.getByTestId(`group-agg-${optEast}__${optTodo}-${fBudget}-USD`)).toContainText("150");
    await expect(page.getByTestId(`group-agg-${optEast}__${optTodo}-${fBudget}-CNY`)).toContainText("200");

    // Level 2 subgroup East -> done (3 rows: score 80+60+10=150, USD 40, CNY 300+150=450)
    await expect(page.getByTestId(`group-count-${optEast}__${optDone}`)).toContainText("3");
    await expect(page.getByTestId(`group-agg-${optEast}__${optDone}-${fScore}`)).toContainText("150");
    await expect(page.getByTestId(`group-agg-${optEast}__${optDone}-${fBudget}-USD`)).toContainText("40");
    await expect(page.getByTestId(`group-agg-${optEast}__${optDone}-${fBudget}-CNY`)).toContainText("450");

    // Grand totals row
    const grandTotals = page.getByTestId("table-grand-totals");
    await expect(grandTotals).toBeVisible();
    await expect(page.getByTestId("grand-totals-count")).toContainText("6");
    await expect(page.getByTestId(`grand-total-${fScore}`)).toContainText("310");
    await expect(page.getByTestId(`grand-total-${fBudget}-USD`)).toContainText("190");
    await expect(page.getByTestId(`grand-total-${fBudget}-CNY`)).toContainText("650");

    // Axe-core check with 2-level group summary + grand totals visible (zh-CN)
    await runAxe(page);

    // -------------------------------------------------------------------------
    // Test 3 (T066xT069 Re-Verification): Paste under Active Filter & Multi-Level Sort
    // -------------------------------------------------------------------------
    const top0Uid = expectedEastSortedUids[0]!;
    const top1Uid = expectedEastSortedUids[1]!;

    // Scroll grid viewport horizontally so the `note` column is visible & clickable
    await page.getByTestId("grid-viewport").evaluate((el) => {
      el.scrollLeft = el.scrollWidth;
    });
    const firstNoteCell = page.getByTestId(`grid-cell-${top0Uid}-${fNote}`);
    await expect(firstNoteCell).toBeVisible();
    await firstNoteCell.click();

    await page.getByTestId("grid-paste-btn").click();
    await expect(page.getByTestId("grid-paste-modal")).toBeVisible();
    await page.getByTestId("grid-paste-textarea").fill("Filtered-Paste-1\nFiltered-Paste-2");
    await expect(page.getByTestId("grid-paste-commit-btn")).toBeEnabled();

    const pasteBatchPromise = page.waitForResponse(
      (res) => res.url().includes("/records/batch") && res.request().method() === "POST",
    );
    const postPasteQueryPromise = waitQuery();
    await page.getByTestId("grid-paste-commit-btn").click();
    expect((await pasteBatchPromise).status()).toBe(200);
    expect((await postPasteQueryPromise).status()).toBe(200);
    await expect(page.getByTestId("grid-paste-modal")).toHaveCount(0);

    // Filtered + sorted view remains active and shows the pasted values on top-2 visible rows
    await expect
      .poll(() => getVisibleGridRowUids(page))
      .toEqual(expectedEastSortedUids);
    await expect(page.getByTestId(`grid-cell-${top0Uid}-${fNote}`)).toHaveText("Filtered-Paste-1");
    await expect(page.getByTestId(`grid-cell-${top1Uid}-${fNote}`)).toHaveText("Filtered-Paste-2");

    // -------------------------------------------------------------------------
    // Test 4: Bilingual switch (zh-CN <-> en via tool-avatar) & axe-core
    // -------------------------------------------------------------------------
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(page.getByTestId("table-group-summary")).toContainText("Group Summary");
    await expect(page.getByTestId("table-grand-totals")).toContainText("Grand Totals");
    await expect(page.getByTestId("query-apply-btn")).toContainText("Apply");
    await runAxe(page);

    // Switch back to zh-CN
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "简体中文" }).click();
    await page.getByTestId("tool-avatar").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(page.getByTestId("table-group-summary")).toContainText("分组汇总");

    // Clear filter & reload page -> verify via API & UI that ONLY top0Uid & top1Uid changed
    // and ALL 6 filtered-out West rows + remaining 4 East rows remained 100% unchanged!
    await page.getByTestId("query-reset-btn").click();
    await expect(page.getByTestId("table-group-summary")).toHaveCount(0);
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(12);

    await page.reload();
    await expect(page.getByTestId("virtual-table-grid")).toBeVisible();
    await expect.poll(() => getVisibleGridRowUids(page)).toHaveLength(12);

    const finalMap = await fetchAllRecordsMap(page, puid, tuid);
    expect(finalMap.size).toBe(12);

    for (const [ruid, spec] of specByUid.entries()) {
      const rec = finalMap.get(ruid);
      expect(rec, `record ${spec.key} missing`).toBeTruthy();
      if (ruid === top0Uid) {
        expect(rec!.values[fNote]).toBe("Filtered-Paste-1");
      } else if (ruid === top1Uid) {
        expect(rec!.values[fNote]).toBe("Filtered-Paste-2");
      } else {
        const expectedNote = spec.note ?? null;
        const actualNote = rec!.values[fNote] ?? null;
        expect(actualNote, `row ${spec.key} note must remain unchanged`).toBe(expectedNote);
      }
    }

    // Confirm UI cells after reload reflect the exact pasted values on top0Uid & top1Uid and untouched West row W1
    await page.getByTestId("grid-viewport").evaluate((el) => {
      el.scrollLeft = el.scrollWidth;
    });
    await expect(page.getByTestId(`grid-cell-${top0Uid}-${fNote}`)).toHaveText("Filtered-Paste-1");
    await expect(page.getByTestId(`grid-cell-${top1Uid}-${fNote}`)).toHaveText("Filtered-Paste-2");
    await expect(page.getByTestId(`grid-cell-${uidByKey.get("W1")!}-${fNote}`)).toHaveText("west-1");

    await ctx.close();
  });
});
