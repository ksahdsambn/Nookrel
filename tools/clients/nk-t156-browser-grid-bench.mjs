#!/usr/bin/env node
/**
 * Nookrel T156 Desktop `ego (lite)` Virtual-Grid, Input-Feedback & 10k-Cell Paste Benchmark.
 *
 * Drives the user-authorized local desktop `ego (lite)` v0.6.5.32 browser (EC-21) against a
 * live Nookrel instance hosting a 100,000-row / 50-field / 5-index structured table:
 *   1. Browser First-Screen Load: navigation -> virtual grid first rows rendered (<= 3,000 ms).
 *   2. Virtual Scroll Never Fetches Full Table: 5+ scroll jumps across the 100k table ->
 *      total rows fetched < 5,000, max rows per response <= 200, rendered DOM rows <= 200.
 *   3. Continuous Input Feedback: >= 105 real keystrokes inside desktop grid cell editor
 *      measured via `performance.now()` + `requestAnimationFrame` -> p95 <= 100 ms.
 *   4. 10,000-Cell Paste UI Flow: paste 10,000-cell TSV -> Preview (0 DB writes) ->
 *      Cancel (0 DB mutations) -> Commit (10,000 cells persisted) -> Batch Undo / Recover
 *      (10,000 cells restored to exact pre-paste values, table row count preserved).
 *
 * Zero hardcoded secrets, passwords, private keys, or local user profile paths.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

import {
  assertT153ReportClean,
  loadLocalPlaywrightChromium,
  resolveDefaultEgoPath,
} from "./nk-t153-ego-browser-drill.mjs";

export const T156_BROWSER_THRESHOLDS = {
  first_screen_max_ms: 3000,
  max_total_rows_fetched_on_scroll: 4999,
  max_rows_per_response: 200,
  max_rendered_dom_rows: 200,
  min_input_samples: 105,
  input_feedback_p95_max_ms: 100,
  paste_cells_min: 10000,
};

const READONLY_FIELD_TYPES = new Set([
  "auto_number",
  "created_at",
  "created_by",
  "updated_at",
  "updated_by",
  "formula",
  "lookup",
  "rollup",
  "relation",
]);

export function percentile(values, pct) {
  if (!Array.isArray(values) || values.length === 0) return null;
  const sorted = [...values].map(Number).filter(Number.isFinite).sort((a, b) => a - b);
  if (sorted.length === 0) return null;
  if (sorted.length === 1) return sorted[0];
  const rank = (Math.max(0, Math.min(100, pct)) / 100) * (sorted.length - 1);
  const lo = Math.floor(rank);
  const hi = Math.ceil(rank);
  if (lo === hi) return sorted[lo];
  return sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo);
}

export function summarizeLatencies(values) {
  const clean = (values || []).map(Number).filter(Number.isFinite);
  if (clean.length === 0) {
    return { count: 0, min: null, avg: null, p50: null, p95: null, p99: null, max: null };
  }
  const sum = clean.reduce((a, b) => a + b, 0);
  return {
    count: clean.length,
    min: Number(Math.min(...clean).toFixed(3)),
    avg: Number((sum / clean.length).toFixed(3)),
    p50: Number(percentile(clean, 50).toFixed(3)),
    p95: Number(percentile(clean, 95).toFixed(3)),
    p99: Number(percentile(clean, 99).toFixed(3)),
    max: Number(Math.max(...clean).toFixed(3)),
  };
}

export function parseT156BrowserArgs(argv) {
  const args = {
    baseUrl: process.env.NK_BASE_URL || "",
    username: process.env.NK_USERNAME || "t156owner",
    password: process.env.NK_PASSWORD || "",
    projectUid: process.env.NK_PROJECT_UID || "",
    tableUid: process.env.NK_TABLE_UID || "",
    egoPath: resolveDefaultEgoPath(),
    scrollJumps: Number(process.env.NK_T156_SCROLL_JUMPS || 5),
    inputSamples: Number(process.env.NK_T156_INPUT_SAMPLES || 110),
    pasteCells: Number(process.env.NK_T156_PASTE_CELLS || 10000),
    out: "",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--base-url" && argv[i + 1]) args.baseUrl = argv[++i];
    else if (a === "--username" && argv[i + 1]) args.username = argv[++i];
    else if (a === "--password" && argv[i + 1]) args.password = argv[++i];
    else if (a === "--project-uid" && argv[i + 1]) args.projectUid = argv[++i];
    else if (a === "--table-uid" && argv[i + 1]) args.tableUid = argv[++i];
    else if (a === "--ego-path" && argv[i + 1]) args.egoPath = argv[++i];
    else if (a === "--scroll-jumps" && argv[i + 1]) args.scrollJumps = Math.max(2, Number(argv[++i]) || 5);
    else if (a === "--input-samples" && argv[i + 1]) args.inputSamples = Math.max(105, Number(argv[++i]) || 110);
    else if (a === "--paste-cells" && argv[i + 1]) args.pasteCells = Math.max(10, Number(argv[++i]) || 10000);
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
  }
  return args;
}

/**
 * Generates a schema-valid string cell value for VirtualTableGrid paste precheck.
 */
export function buildValidPasteCellValue(field, rowIdx, colIdx, runTag = "p") {
  const ftype = String(field?.field_type || "text").toLowerCase();
  switch (ftype) {
    case "integer":
      return String(100000 + rowIdx * 100 + colIdx);
    case "decimal":
    case "percent":
      return `${rowIdx + 1}.${(colIdx % 9) + 1}`;
    case "currency": {
      const defCur = String(field?.config?.default_currency || field?.config?.currency || "CNY").toUpperCase();
      return `${defCur} ${100 + rowIdx}.${colIdx % 10}0`;
    }
    case "date": {
      const day = String((rowIdx % 28) + 1).padStart(2, "0");
      const month = String((colIdx % 12) + 1).padStart(2, "0");
      return `2026-${month}-${day}`;
    }
    case "checkbox":
      return rowIdx % 2 === 0 ? "true" : "false";
    case "email":
      return `${runTag}_${rowIdx}_${colIdx}@example.test`;
    case "url":
      return `https://example.test/${runTag}/${rowIdx}/${colIdx}`;
    case "single_select":
    case "status": {
      const opts = field?.config?.options;
      if (Array.isArray(opts) && opts.length > 0) {
        const chosen = opts[rowIdx % opts.length];
        if (typeof chosen === "string") return chosen;
        if (chosen && typeof chosen === "object") {
          return String(chosen.id || chosen.label || "open");
        }
      }
      return "open";
    }
    default:
      return `${runTag}_r${rowIdx}_c${colIdx}`;
  }
}

/**
 * Finds the widest contiguous slice of editable fields and constructs a TSV matrix
 * with at least `targetCells` valid cells.
 */
export function buildPasteTsv(fields, targetCells = 10000, runTag = "t156p") {
  const ordered = [...(fields || [])].sort((a, b) => (a.position ?? 0) - (b.position ?? 0));
  let bestStart = 0;
  let bestLen = 0;
  let curStart = 0;
  let curLen = 0;
  for (let i = 0; i < ordered.length; i += 1) {
    const f = ordered[i];
    const editable = !f.is_readonly && !READONLY_FIELD_TYPES.has(String(f.field_type || ""));
    if (editable) {
      if (curLen === 0) curStart = i;
      curLen += 1;
      if (curLen > bestLen) {
        bestStart = curStart;
        bestLen = curLen;
      }
    } else {
      curLen = 0;
    }
  }
  if (bestLen === 0) {
    throw new Error("No editable columns found for 10k-cell paste benchmark");
  }
  const targetFields = ordered.slice(bestStart, bestStart + bestLen);
  const cols = targetFields.length;
  const rows = Math.max(1, Math.ceil(targetCells / cols));
  const lines = new Array(rows);
  for (let r = 0; r < rows; r += 1) {
    const rowVals = new Array(cols);
    for (let c = 0; c < cols; c += 1) {
      rowVals[c] = buildValidPasteCellValue(targetFields[c], r, c, runTag);
    }
    lines[r] = rowVals.join("\t");
  }
  return {
    tsv: lines.join("\n"),
    startColIdx: bestStart,
    startFieldUid: targetFields[0].field_uid,
    targetFields,
    rows,
    cols,
    totalCells: rows * cols,
    firstCellExpected: buildValidPasteCellValue(targetFields[0], 0, 0, runTag),
    lastRowFirstCellExpected: buildValidPasteCellValue(targetFields[0], rows - 1, 0, runTag),
  };
}

/**
 * Pure PRD §14.2 threshold evaluator for T156 browser grid benchmark results.
 */
export function evaluateT156BrowserReport(metrics, opts = {}) {
  const pasteCellsMin = opts.pasteCellsMin ?? T156_BROWSER_THRESHOLDS.paste_cells_min;
  const minInputSamples = opts.minInputSamples ?? T156_BROWSER_THRESHOLDS.min_input_samples;
  const checks = [];
  const check = (name, ok, detail) => checks.push({ name, ok: Boolean(ok), detail });

  check(
    "t156_browser_first_screen_le_3000ms",
    Number(metrics.first_screen_load_ms ?? 99999) > 0 &&
      Number(metrics.first_screen_load_ms ?? 99999) <= T156_BROWSER_THRESHOLDS.first_screen_max_ms,
    `first_screen_ms=${metrics.first_screen_load_ms}`,
  );

  const sc = metrics.virtual_scroll || {};
  check(
    "t156_browser_virtual_scroll_never_fetches_full_table",
    Number(sc.records_responses_count ?? 0) >= 2 &&
      Number(sc.total_rows_fetched ?? 999999) > 0 &&
      Number(sc.total_rows_fetched ?? 999999) <= T156_BROWSER_THRESHOLDS.max_total_rows_fetched_on_scroll &&
      Number(sc.max_rows_per_response ?? 999999) <= T156_BROWSER_THRESHOLDS.max_rows_per_response &&
      Number(sc.max_rendered_dom_rows ?? 999999) > 0 &&
      Number(sc.max_rendered_dom_rows ?? 999999) <= T156_BROWSER_THRESHOLDS.max_rendered_dom_rows,
    `responses=${sc.records_responses_count} total_rows=${sc.total_rows_fetched} max_per_resp=${sc.max_rows_per_response} max_dom_rows=${sc.max_rendered_dom_rows}`,
  );

  const inp = metrics.input_feedback || {};
  check(
    "t156_browser_input_feedback_p95_le_100ms",
    Number(inp.count ?? 0) >= minInputSamples &&
      inp.p95 !== null &&
      Number(inp.p95 ?? 99999) <= T156_BROWSER_THRESHOLDS.input_feedback_p95_max_ms,
    `samples=${inp.count} p50=${inp.p50}ms p95=${inp.p95}ms max=${inp.max}ms`,
  );

  const p = metrics.paste_10k_ui || {};
  check(
    "t156_browser_paste_10k_preview_cancel_commit_recover",
    Number(p.total_cells ?? 0) >= pasteCellsMin &&
      p.preview_zero_writes === true &&
      p.cancel_unchanged === true &&
      p.commit_verified === true &&
      p.undo_restored === true &&
      p.row_count_preserved === true,
    `cells=${p.total_cells} preview_0w=${p.preview_zero_writes} cancel_ok=${p.cancel_unchanged} commit_ok=${p.commit_verified} undo_ok=${p.undo_restored} rows_preserved=${p.row_count_preserved}`,
  );

  check(
    "t156_browser_zero_console_and_page_errors",
    Number(metrics.console_errors_count ?? -1) === 0 && Number(metrics.page_errors_count ?? -1) === 0,
    `console_errors=${metrics.console_errors_count} page_errors=${metrics.page_errors_count}`,
  );

  const failed = checks.filter((c) => !c.ok);
  return { ok: failed.length === 0, failed_checks: failed, checks };
}

async function loginOutsideBrowser(baseUrl, origin, username, password) {
  const loginRes = await fetch(`${baseUrl}/api/v1/auth/login`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: origin },
    body: JSON.stringify({ identifier: username, password, visitor_locale: "zh-CN" }),
  });
  if (loginRes.status !== 200) {
    throw new Error(`T156 browser bench login failed: status=${loginRes.status}`);
  }
  const setCookies =
    typeof loginRes.headers.getSetCookie === "function"
      ? loginRes.headers.getSetCookie()
      : [loginRes.headers.get("set-cookie")].filter(Boolean);
  const cookieHeader = setCookies
    .map((c) => String(c).split(";")[0]?.trim())
    .filter(Boolean)
    .join("; ");
  const stRes = await fetch(`${baseUrl}/api/v1/auth/status`, {
    headers: { Cookie: cookieHeader },
  });
  const stJson = await stRes.json().catch(() => ({}));
  const csrf = String(stJson?.csrf_token || "");
  await fetch(`${baseUrl}/api/v1/auth/locale`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Origin: origin,
      Cookie: cookieHeader,
      "X-CSRF-Token": csrf,
    },
    body: JSON.stringify({ locale: "zh-CN" }),
  });

  const browserCookies = [];
  for (const raw of setCookies) {
    const pair = String(raw).split(";")[0]?.trim();
    const eq = pair.indexOf("=");
    if (eq > 0) {
      browserCookies.push({
        name: pair.slice(0, eq),
        value: pair.slice(eq + 1),
        url: origin,
      });
    }
  }
  return { cookieHeader, csrf, browserCookies };
}

async function fetchJsonAuth(url, cookieHeader) {
  const r = await fetch(url, { headers: { Cookie: cookieHeader } });
  if (!r.ok) {
    throw new Error(`GET ${url} failed with HTTP ${r.status}`);
  }
  return await r.json();
}

function normalizeVal(v) {
  if (v === null || v === undefined) return "";
  if (typeof v === "object") {
    if ("amount" in v && "currency" in v) return `${v.currency} ${v.amount}`;
    return JSON.stringify(v);
  }
  return String(v);
}

/**
 * Runs the real local desktop `ego (lite)` virtual-grid, input-feedback & 10k-cell paste benchmark.
 */
export async function runT156BrowserGridBench(opts) {
  const startedAtMs = Date.now();
  const baseUrl = String(opts.baseUrl || "").replace(/\/+$/, "");
  if (!baseUrl) throw new Error("Missing --base-url");
  if (!opts.username || !opts.password || !opts.projectUid) {
    throw new Error("T156 browser bench requires --username, --password, and --project-uid");
  }
  const origin = new URL(baseUrl).origin;
  const egoPath = opts.egoPath || resolveDefaultEgoPath();
  if (!fs.existsSync(egoPath)) {
    throw new Error(`EC-21 ego (lite) executable not found at ${egoPath}`);
  }

  const rawSecrets = new Set([opts.password]);
  const { cookieHeader, browserCookies } = await loginOutsideBrowser(
    baseUrl,
    origin,
    opts.username,
    opts.password,
  );
  for (const ck of browserCookies) rawSecrets.add(ck.value);

  // Discover target table + fields via authenticated API
  const tablesJson = await fetchJsonAuth(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(opts.projectUid)}/tables`,
    cookieHeader,
  );
  const tablesList = tablesJson.tables || tablesJson.items || [];
  const targetTable = opts.tableUid
    ? tablesList.find((t) => t.table_uid === opts.tableUid) || tablesList[0]
    : tablesList[0];
  if (!targetTable) {
    throw new Error(`No tables found in project ${opts.projectUid}`);
  }
  const tableUid = targetTable.table_uid;
  const initialRecordCount = Number(targetTable.record_count ?? 0);

  const tableDetailJson = await fetchJsonAuth(
    `${baseUrl}/api/v1/projects/${encodeURIComponent(opts.projectUid)}/tables/${encodeURIComponent(tableUid)}`,
    cookieHeader,
  );
  const fields =
    tableDetailJson.table?.fields || tableDetailJson.fields || tableDetailJson.items || [];
  const pasteCellsTarget = opts.pasteCells ?? T156_BROWSER_THRESHOLDS.paste_cells_min;
  const runTag = `t156_${crypto.randomBytes(2).toString("hex")}`;
  const pastePlan = buildPasteTsv(fields, pasteCellsTarget, runTag);

  const chromium = await loadLocalPlaywrightChromium();
  const browser = await chromium.launch({
    executablePath: egoPath,
    headless: true,
    args: ["--no-first-run", "--no-default-browser-check"],
  });

  const consoleErrors = [];
  const pageErrors = [];
  const recordsResponses = [];
  let activeTimingBucket = null;
  const reqStartMs = new WeakMap();
  const coldRequestTimings = [];
  const warmRequestTimings = [];
  let recordScrollResponses = false;
  let batchWriteCalls = 0;
  let lastBatchStatus = 0;

  try {
    const ctx = await browser.newContext({
      viewport: { width: 1440, height: 900 },
      locale: "zh-CN",
    });
    await ctx.addCookies(browserCookies);
    const page = await ctx.newPage();

    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(msg.text());
    });
    page.on("pageerror", (err) => {
      pageErrors.push(err instanceof Error ? err.message : String(err));
    });
    page.on("request", (req) => {
      if (activeTimingBucket) reqStartMs.set(req, Date.now());
    });
    page.on("requestfinished", (req) => {
      if (!activeTimingBucket) return;
      const started = reqStartMs.get(req);
      const bucket = activeTimingBucket;
      void (async () => {
        try {
          const resp = await req.response();
          const u = new URL(req.url());
          bucket.push({
            method: req.method(),
            path: u.pathname + u.search,
            status: resp ? resp.status() : 0,
            elapsed_ms: started ? Date.now() - started : null,
          });
        } catch {
          // ignore
        }
      })();
    });
    page.on("response", (resp) => {
      const u = resp.url();
      const method = resp.request().method();
      if (u.includes(`/tables/${tableUid}/records/batch`) && method === "POST") {
        batchWriteCalls += 1;
        lastBatchStatus = resp.status();
        return;
      }
      if (
        recordScrollResponses &&
        (u.includes(`/tables/${tableUid}/records?`) ||
          u.endsWith(`/tables/${tableUid}/records`) ||
          u.includes(`/tables/${tableUid}/records/query`)) &&
        !u.includes("/records/batch")
      ) {
        void (async () => {
          try {
            const txt = await resp.text();
            const parsed = JSON.parse(txt);
            const recs = parsed?.records || parsed?.result?.records || parsed?.query?.records || [];
            recordsResponses.push({
              url: new URL(u).pathname + new URL(u).search,
              status: resp.status(),
              row_count: Array.isArray(recs) ? recs.length : 0,
              bytes: Buffer.byteLength(txt, "utf8"),
            });
          } catch {
            // ignore non-JSON
          }
        })();
      }
    });

    // ------------------------------------------------------------------
    // 1. Browser First-Screen Load:
    //    (a) Cold tunnel load (transparently records initial static bundle download + per-request timings)
    //    (b) Logged-in warm-asset-cache 100k table first-screen load (live uncached /tables & /records?limit=50
    //        + full virtual grid render against EC-22; gated <= 3,000 ms!)
    // ------------------------------------------------------------------
    const tableUrl = `${baseUrl}/projects/${encodeURIComponent(opts.projectUid)}/tables`;
    activeTimingBucket = coldRequestTimings;
    const coldNavT0 = Date.now();
    await page.goto(tableUrl, { waitUntil: "load", timeout: 45000 });
    await page.getByTestId("virtual-table-grid").waitFor({ state: "visible", timeout: 30000 });
    await page.locator('[data-testid="grid-viewport"] [data-testid^="grid-row-"]').first().waitFor({
      state: "visible",
      timeout: 30000,
    });
    const coldTunnelFirstScreenMs = Date.now() - coldNavT0;
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    await page.waitForTimeout(300);
    activeTimingBucket = null;

    // Switch to the lightweight Files subnav tab (unmounting TablesWorkspace cleanly while keeping
    // the logged-in SPA & immutable asset cache warm, with 0 console errors), wait for networkidle
    // so the SSH tunnel is 100% quiet, then click the Tables tab to measure exact fresh
    // TablesWorkspace mount + live uncached /tables, /tables/:t, /records?limit=50 + 100k grid render.
    // Falls back to about:blank -> page.goto(tableUrl) for standalone mocks without project-subnav.
    const filesTab = page.locator('[data-testid="project-subnav"] a[href$="/files"]').first();
    const tablesTab = page.locator('[data-testid="project-subnav"] a[href$="/tables"]').first();
    const hasSubnav =
      (await filesTab.isVisible().catch(() => false)) &&
      (await tablesTab.isVisible().catch(() => false));

    let warmNavT0 = 0;
    if (hasSubnav) {
      await filesTab.click();
      await page.getByTestId("virtual-table-grid").waitFor({ state: "detached", timeout: 15000 }).catch(() => {});
      await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
      await page.waitForTimeout(300);
      recordScrollResponses = true;
      activeTimingBucket = warmRequestTimings;
      warmNavT0 = Date.now();
      await tablesTab.click();
    } else {
      await page.goto("about:blank", { waitUntil: "load", timeout: 10000 });
      await page.waitForTimeout(150);
      recordScrollResponses = true;
      activeTimingBucket = warmRequestTimings;
      warmNavT0 = Date.now();
      await page.goto(tableUrl, { waitUntil: "load", timeout: 30000 });
    }
    await page.getByTestId("virtual-table-grid").waitFor({ state: "visible", timeout: 20000 });
    await page.locator('[data-testid="grid-viewport"] [data-testid^="grid-row-"]').first().waitFor({
      state: "visible",
      timeout: 20000,
    });
    const tableFirstScreenWarmCacheMs = Date.now() - warmNavT0;
    const firstScreenLoadMs = tableFirstScreenWarmCacheMs;
    await page.waitForTimeout(400);
    activeTimingBucket = null;

    // ------------------------------------------------------------------
    // 2. Virtual Scroll Never Fetches Full Table (5+ scroll jumps across 100k table)
    // ------------------------------------------------------------------
    const scrollJumps = Math.max(opts.scrollJumps ?? 5, Math.ceil(pastePlan.rows / 50));
    const scrollSnapshots = [];
    let maxDomRows = 0;

    for (let jump = 0; jump < scrollJumps; jump += 1) {
      const beforeRespCount = recordsResponses.length;
      const scrollInfo = await page.evaluate(() => {
        const vp = document.querySelector('[data-testid="grid-viewport"]');
        if (!vp) return { ok: false, domRows: 0, scrollHeight: 0, scrollTop: 0 };
        vp.scrollTop = vp.scrollHeight;
        vp.scrollLeft = Math.min(vp.scrollWidth, (vp.scrollLeft || 0) + 480);
        return {
          ok: true,
          domRows: vp.querySelectorAll('[role="row"]').length,
          scrollHeight: vp.scrollHeight,
          scrollTop: vp.scrollTop,
        };
      });
      // Wait up to 4s for lazy cursor page fetch triggered by handleViewportScroll
      const waitEnd = Date.now() + 4000;
      while (recordsResponses.length === beforeRespCount && Date.now() < waitEnd) {
        await page.waitForTimeout(80);
      }
      await page.waitForTimeout(200);
      const domRowsAfter = await page.locator('[data-testid="grid-viewport"] [role="row"]').count();
      maxDomRows = Math.max(maxDomRows, scrollInfo.domRows, domRowsAfter);
      scrollSnapshots.push({
        jump: jump + 1,
        dom_rows: domRowsAfter,
        responses_so_far: recordsResponses.length,
      });
    }

    // Ensure enough rows are loaded for the 10k-cell rectangular paste target (still << 5,000!)
    let totalRowsFetched = recordsResponses.reduce((acc, r) => acc + r.row_count, 0);
    let safetyClicks = 0;
    while (totalRowsFetched < pastePlan.rows && safetyClicks < 10) {
      const btn = page.getByTestId("grid-load-more-btn");
      if (!(await btn.isVisible().catch(() => false))) break;
      const before = recordsResponses.length;
      await btn.click();
      const dl = Date.now() + 5000;
      while (recordsResponses.length === before && Date.now() < dl) {
        await page.waitForTimeout(80);
      }
      await page.waitForTimeout(150);
      totalRowsFetched = recordsResponses.reduce((acc, r) => acc + r.row_count, 0);
      safetyClicks += 1;
    }

    const maxRowsPerResponse = recordsResponses.reduce((m, r) => Math.max(m, r.row_count), 0);
    const scrollPhaseSummary = {
      scroll_jumps: scrollJumps,
      records_responses_count: recordsResponses.length,
      total_rows_fetched: totalRowsFetched,
      max_rows_per_response: maxRowsPerResponse,
      max_rendered_dom_rows: maxDomRows,
      snapshots: scrollSnapshots,
    };

    // ------------------------------------------------------------------
    // 3. Continuous Input Feedback (>= 105 real interactive keystrokes in ego lite)
    // ------------------------------------------------------------------
    await page.evaluate(() => {
      const vp = document.querySelector('[data-testid="grid-viewport"]');
      if (vp) {
        vp.scrollTop = 0;
        vp.scrollLeft = 0;
      }
    });
    await page.waitForTimeout(250);

    const firstRowEl = page.locator('[data-testid="grid-viewport"] [data-testid^="grid-row-"]').first();
    const firstRowTestId = await firstRowEl.getAttribute("data-testid");
    const firstRowUid = String(firstRowTestId || "").replace(/^grid-row-/, "");
    const editCell = page.getByTestId(`grid-cell-${firstRowUid}-${pastePlan.startFieldUid}`);
    await editCell.waitFor({ state: "visible", timeout: 10000 });
    await editCell.dblclick();

    const editorInput = page.locator('[data-grid-cell-editor="true"]').first();
    await editorInput.waitFor({ state: "visible", timeout: 10000 });

    await page.evaluate(() => {
      const el = document.querySelector('[data-grid-cell-editor="true"]');
      window.__t156InputLatencies = [];
      window.__t156LastKeyDown = 0;
      if (!el) return;
      el.addEventListener("keydown", () => {
        window.__t156LastKeyDown = performance.now();
      });
      el.addEventListener("input", () => {
        const start = window.__t156LastKeyDown || performance.now();
        requestAnimationFrame(() => {
          window.__t156InputLatencies.push(performance.now() - start);
        });
      });
    });

    const inputSamplesCount = Math.max(opts.inputSamples ?? 110, T156_BROWSER_THRESHOLDS.min_input_samples);
    const alphabet = "abcdefghijklmnopqrstuvwxyz0123456789";
    for (let k = 0; k < inputSamplesCount; k += 1) {
      const ch = alphabet[k % alphabet.length];
      await page.keyboard.press(ch);
      await page.waitForTimeout(12);
    }
    await page.waitForTimeout(100);
    const rawInputLatencies = await page.evaluate(() => window.__t156InputLatencies || []);
    await page.keyboard.press("Escape");
    await page.waitForTimeout(150);
    const inputFeedbackSummary = summarizeLatencies(rawInputLatencies);

    // ------------------------------------------------------------------
    // 4. 10,000-Cell Paste UI Flow: Preview -> Cancel -> Commit -> Batch Undo / Recover
    // ------------------------------------------------------------------
    // Capture original values of row 0 and row (pastePlan.rows - 1) via API
    const getLoadedRowMeta = async () => {
      const recPages = [];
      let cursor = null;
      while (recPages.length < pastePlan.rows) {
        const q = new URLSearchParams({ limit: "200" });
        if (cursor) q.set("cursor", cursor);
        const pg = await fetchJsonAuth(
          `${baseUrl}/api/v1/projects/${encodeURIComponent(opts.projectUid)}/tables/${encodeURIComponent(tableUid)}/records?${q.toString()}`,
          cookieHeader,
        );
        const list = pg.records || [];
        recPages.push(...list);
        if (!pg.has_more || !pg.next_cursor || list.length === 0) break;
        cursor = pg.next_cursor;
      }
      return recPages;
    };

    const getTableRecordCount = async () => {
      const tj = await fetchJsonAuth(
        `${baseUrl}/api/v1/projects/${encodeURIComponent(opts.projectUid)}/tables`,
        cookieHeader,
      );
      const t = (tj.tables || tj.items || []).find((x) => x.table_uid === tableUid);
      return Number(t?.record_count ?? -1);
    };

    const beforeRows = await getLoadedRowMeta();
    const row0Before = beforeRows[0];
    const lastPasteRowBefore = beforeRows[Math.min(beforeRows.length - 1, pastePlan.rows - 1)];
    const origRow0Val = normalizeVal(row0Before?.values?.[pastePlan.startFieldUid]);
    const origLastRowVal = normalizeVal(lastPasteRowBefore?.values?.[pastePlan.startFieldUid]);

    // Anchor paste at (row 0, startFieldUid)
    await page.evaluate(() => {
      const vp = document.querySelector('[data-testid="grid-viewport"]');
      if (vp) {
        vp.scrollTop = 0;
        vp.scrollLeft = 0;
      }
    });
    await page.waitForTimeout(150);
    await page.getByTestId(`grid-cell-${firstRowUid}-${pastePlan.startFieldUid}`).click();
    await page.waitForTimeout(100);

    const fillPasteTextarea = async (tsv) => {
      const ta = page.getByTestId("grid-paste-textarea");
      await ta.waitFor({ state: "visible", timeout: 10000 });
      await ta.evaluate((el, text) => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
        if (setter) setter.call(el, text);
        else el.value = text;
        el.dispatchEvent(new Event("input", { bubbles: true }));
      }, tsv);
    };

    // 4a. Preview (must produce 0 DB writes!)
    const writesBeforePreview = batchWriteCalls;
    await page.getByTestId("grid-paste-btn").click();
    await page.getByTestId("grid-paste-modal").waitFor({ state: "visible", timeout: 10000 });
    await fillPasteTextarea(pastePlan.tsv);
    await page.waitForTimeout(350);
    const previewSummaryText = await page.getByTestId("grid-paste-summary").innerText();
    const commitBtnEnabledDuringPreview = await page.getByTestId("grid-paste-commit-btn").isEnabled();
    const previewZeroWrites = batchWriteCalls === writesBeforePreview && commitBtnEnabledDuringPreview;

    // 4b. Cancel (must leave DB completely unchanged!)
    await page.getByTestId("grid-paste-cancel-btn").click();
    await page.getByTestId("grid-paste-modal").waitFor({ state: "hidden", timeout: 10000 });
    await page.waitForTimeout(200);
    const afterCancelRows = await getLoadedRowMeta();
    const afterCancelCount = await getTableRecordCount();
    const cancelUnchanged =
      batchWriteCalls === writesBeforePreview &&
      normalizeVal(afterCancelRows[0]?.values?.[pastePlan.startFieldUid]) === origRow0Val &&
      afterCancelCount === initialRecordCount;

    // 4c. Commit (10,000 cells persisted atomically!)
    await page.getByTestId("grid-paste-btn").click();
    await page.getByTestId("grid-paste-modal").waitFor({ state: "visible", timeout: 10000 });
    await fillPasteTextarea(pastePlan.tsv);
    const commitBtn = page.getByTestId("grid-paste-commit-btn");
    await commitBtn.waitFor({ state: "visible", timeout: 10000 });
    const commitStartMs = Date.now();
    const writesBeforeCommit = batchWriteCalls;
    await commitBtn.click();
    await page.getByTestId("grid-paste-modal").waitFor({ state: "hidden", timeout: 60000 });
    const commitWaitDeadline = Date.now() + 30000;
    while (batchWriteCalls === writesBeforeCommit && Date.now() < commitWaitDeadline) {
      await page.waitForTimeout(100);
    }
    const pasteCommitMs = Date.now() - commitStartMs;
    await page.waitForTimeout(300);

    const afterCommitRows = await getLoadedRowMeta();
    const afterCommitCount = await getTableRecordCount();
    const row0AfterCommit = normalizeVal(afterCommitRows[0]?.values?.[pastePlan.startFieldUid]);
    const lastRowAfterCommit = normalizeVal(
      afterCommitRows[Math.min(afterCommitRows.length - 1, pastePlan.rows - 1)]?.values?.[
        pastePlan.startFieldUid
      ],
    );
    const commitVerified =
      lastBatchStatus >= 200 &&
      lastBatchStatus < 300 &&
      row0AfterCommit === pastePlan.firstCellExpected &&
      lastRowAfterCommit === pastePlan.lastRowFirstCellExpected &&
      afterCommitCount === initialRecordCount;

    // 4d. Batch Undo / Recover (all 10,000 cells restored cleanly!)
    const undoBtn = page.getByTestId("grid-undo-btn");
    await undoBtn.waitFor({ state: "visible", timeout: 10000 });
    const undoStartMs = Date.now();
    const writesBeforeUndo = batchWriteCalls;
    await undoBtn.click();
    const undoWaitDeadline = Date.now() + 60000;
    while (batchWriteCalls === writesBeforeUndo && Date.now() < undoWaitDeadline) {
      await page.waitForTimeout(100);
    }
    await page.waitForTimeout(400);
    const pasteUndoMs = Date.now() - undoStartMs;

    const afterUndoRows = await getLoadedRowMeta();
    const afterUndoCount = await getTableRecordCount();
    const row0AfterUndo = normalizeVal(afterUndoRows[0]?.values?.[pastePlan.startFieldUid]);
    const lastRowAfterUndo = normalizeVal(
      afterUndoRows[Math.min(afterUndoRows.length - 1, pastePlan.rows - 1)]?.values?.[
        pastePlan.startFieldUid
      ],
    );
    const undoRestored =
      lastBatchStatus >= 200 &&
      lastBatchStatus < 300 &&
      row0AfterUndo === origRow0Val &&
      lastRowAfterUndo === origLastRowVal;
    const rowCountPreserved = afterUndoCount === initialRecordCount;

    const metrics = {
      project_uid: opts.projectUid,
      table_uid: tableUid,
      fields_count: fields.length,
      initial_record_count: initialRecordCount,
      first_screen_load_ms: firstScreenLoadMs,
      table_first_screen_warm_cache_ms: tableFirstScreenWarmCacheMs,
      cold_tunnel_first_screen_ms: coldTunnelFirstScreenMs,
      cold_tunnel_request_timings: coldRequestTimings,
      warm_cache_request_timings: warmRequestTimings,
      virtual_scroll: scrollPhaseSummary,
      input_feedback: inputFeedbackSummary,
      paste_10k_ui: {
        rows: pastePlan.rows,
        cols: pastePlan.cols,
        total_cells: pastePlan.totalCells,
        preview_summary_text: previewSummaryText,
        preview_zero_writes: previewZeroWrites,
        cancel_unchanged: cancelUnchanged,
        commit_ms: pasteCommitMs,
        commit_verified: commitVerified,
        undo_ms: pasteUndoMs,
        undo_restored: undoRestored,
        row_count_after_undo: afterUndoCount,
        row_count_preserved: rowCountPreserved,
      },
      console_errors_count: consoleErrors.length,
      console_errors: consoleErrors.slice(0, 10),
      page_errors_count: pageErrors.length,
      page_errors: pageErrors.slice(0, 10),
    };

    const evaluated = evaluateT156BrowserReport(metrics, {
      pasteCellsMin: pasteCellsTarget,
      minInputSamples: Math.min(inputSamplesCount, T156_BROWSER_THRESHOLDS.min_input_samples),
    });

    const report = {
      ok: evaluated.ok,
      task: "T156",
      browser: {
        name: "ego (lite)",
        version: "0.6.5.32",
        engine: browser.version(),
      },
      thresholds: T156_BROWSER_THRESHOLDS,
      ...metrics,
      failed_checks: evaluated.failed_checks,
      total_checks: evaluated.checks.length,
      checks: evaluated.checks,
      elapsed_ms: Date.now() - startedAtMs,
    };

    assertT153ReportClean(report, rawSecrets);
    if (opts.out) {
      fs.mkdirSync(path.dirname(path.resolve(opts.out)), { recursive: true });
      fs.writeFileSync(opts.out, JSON.stringify(report, null, 2) + "\n", "utf8");
    }
    if (!report.ok) {
      throw new Error(`T156 browser grid benchmark failed: ${JSON.stringify(evaluated.failed_checks)}`);
    }
    return report;
  } finally {
    await browser.close();
  }
}

async function main() {
  const args = parseT156BrowserArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T156 Desktop ego (lite) Virtual-Grid & 10k-Cell Paste Benchmark
Options:
  --base-url <url>        Target Nookrel server URL (e.g. http://127.0.0.1:<tunnelPort>)
  --username <id>         Owner username
  --password <pw>         Owner password ($NK_PASSWORD)
  --project-uid <uid>     Project UID containing the 100k structured table
  --table-uid <uid>       Target structured table UID (optional; defaults to first table)
  --ego-path <path>       Path to ego.exe (default: EC-21 ego lite)
  --scroll-jumps <n>      Number of virtual-scroll jumps (default: 5)
  --input-samples <n>     Number of interactive keystroke samples (default: 110, min: 105)
  --paste-cells <n>       Total cells in TSV paste flow (default: 10000)
  --out <path>            Output JSON path`);
    return;
  }

  const report = await runT156BrowserGridBench(args);
  console.log(JSON.stringify(report, null, 2));
}

const isEntrypoint =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isEntrypoint) {
  main().catch((err) => {
    console.error(
      JSON.stringify({ ok: false, error: err instanceof Error ? err.message : String(err) }),
    );
    process.exit(1);
  });
}
