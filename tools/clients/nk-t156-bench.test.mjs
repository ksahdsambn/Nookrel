import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

import {
  T156_BROWSER_THRESHOLDS,
  buildPasteTsv,
  buildValidPasteCellValue,
  evaluateT156BrowserReport,
  parseT156BrowserArgs,
  summarizeLatencies,
  runT156BrowserGridBench,
} from "./nk-t156-browser-grid-bench.mjs";
import {
  T156_THRESHOLDS,
  buildT156Config,
  evaluateT156Report,
  parseT156BenchArgs,
} from "./nk-t156-table-search-bench.mjs";
import { resolveDefaultEgoPath } from "./nk-t153-ego-browser-drill.mjs";

test("T156 browser grid helpers: arg parser, 10k-cell TSV builder, latencies, and evaluator", () => {
  const args = parseT156BrowserArgs([
    "--base-url",
    "http://127.0.0.1:18080",
    "--username",
    "t156owner",
    "--password",
    "ephem-pw-1",
    "--project-uid",
    "proj-156",
    "--table-uid",
    "tbl-156",
    "--scroll-jumps",
    "6",
    "--input-samples",
    "115",
    "--paste-cells",
    "10000",
    "--out",
    ".nk-work/T156/browser.json",
  ]);
  assert.equal(args.baseUrl, "http://127.0.0.1:18080");
  assert.equal(args.projectUid, "proj-156");
  assert.equal(args.tableUid, "tbl-156");
  assert.equal(args.scrollJumps, 6);
  assert.equal(args.inputSamples, 115);
  assert.equal(args.pasteCells, 10000);

  const lats = summarizeLatencies([10, 20, 30, 40, 50, 60, 70, 80, 90, 100]);
  assert.equal(lats.count, 10);
  assert.equal(lats.min, 10);
  assert.equal(lats.max, 100);
  assert.ok(lats.p95 >= 95 && lats.p95 <= 100);

  // Field-type value generator
  assert.equal(buildValidPasteCellValue({ field_type: "integer" }, 2, 3, "t"), "100203");
  assert.equal(buildValidPasteCellValue({ field_type: "checkbox" }, 0, 0, "t"), "true");
  assert.equal(buildValidPasteCellValue({ field_type: "date" }, 0, 0, "t"), "2026-01-01");
  assert.equal(
    buildValidPasteCellValue({ field_type: "currency", config: { default_currency: "USD" } }, 1, 2, "t"),
    "USD 101.20",
  );
  assert.equal(
    buildValidPasteCellValue({ field_type: "single_select", config: { options: ["open", "closed"] } }, 1, 0, "t"),
    "closed",
  );

  // 50 editable fields -> 200 rows x 50 cols = 10,000 cells
  const fields50 = Array.from({ length: 50 }, (_, i) => ({
    field_uid: `f_${String(i + 1).padStart(2, "0")}`,
    name: `Col${i + 1}`,
    field_type: i === 3 ? "integer" : i === 4 ? "decimal" : "text",
    position: i,
    is_readonly: false,
  }));
  const plan = buildPasteTsv(fields50, 10000, "p");
  assert.equal(plan.cols, 50);
  assert.equal(plan.rows, 200);
  assert.equal(plan.totalCells, 10000);
  assert.equal(plan.tsv.split("\n").length, 200);
  assert.equal(plan.tsv.split("\n")[0].split("\t").length, 50);

  // Evaluator passes valid metrics and catches every threshold violation
  const validMetrics = {
    first_screen_load_ms: 820,
    virtual_scroll: {
      records_responses_count: 6,
      total_rows_fetched: 300,
      max_rows_per_response: 50,
      max_rendered_dom_rows: 32,
    },
    input_feedback: { count: 110, p50: 8.2, p95: 19.4, max: 35.0 },
    paste_10k_ui: {
      total_cells: 10000,
      preview_zero_writes: true,
      cancel_unchanged: true,
      commit_verified: true,
      undo_restored: true,
      row_count_preserved: true,
    },
    console_errors_count: 0,
    page_errors_count: 0,
  };
  assert.equal(evaluateT156BrowserReport(validMetrics).ok, true);

  const badCases = [
    ["first screen > 3000ms", (m) => (m.first_screen_load_ms = 3001)],
    ["scroll fetched >= 5000 rows", (m) => (m.virtual_scroll.total_rows_fetched = 5000)],
    ["max rows per resp > 200", (m) => (m.virtual_scroll.max_rows_per_response = 201)],
    ["dom rows > 200", (m) => (m.virtual_scroll.max_rendered_dom_rows = 201)],
    ["input samples < 105", (m) => (m.input_feedback.count = 104)],
    ["input p95 > 100ms", (m) => (m.input_feedback.p95 = 100.1)],
    ["paste cells < 10000", (m) => (m.paste_10k_ui.total_cells = 9999)],
    ["preview wrote to DB", (m) => (m.paste_10k_ui.preview_zero_writes = false)],
    ["cancel mutated DB", (m) => (m.paste_10k_ui.cancel_unchanged = false)],
    ["undo failed", (m) => (m.paste_10k_ui.undo_restored = false)],
    ["console error > 0", (m) => (m.console_errors_count = 1)],
  ];
  for (const [label, mutate] of badCases) {
    const m = structuredClone(validMetrics);
    mutate(m);
    assert.equal(evaluateT156BrowserReport(m).ok, false, `Expected failure for: ${label}`);
  }
});

test("T156 browser grid real local ego (lite) run against 50-col virtualized mock grid (10k-cell paste + 110 keystrokes)", async () => {
  const egoPath = resolveDefaultEgoPath();
  assert.ok(fs.existsSync(egoPath), `Expected EC-21 ego (lite) binary at ${egoPath}`);

  const fields = Array.from({ length: 50 }, (_, i) => ({
    field_uid: `fld_${String(i + 1).padStart(2, "0")}`,
    name: `Col${i + 1}`,
    field_type: i === 3 ? "integer" : "text",
    position: i,
    is_readonly: false,
  }));
  const totalRows = 1000;
  const records = Array.from({ length: totalRows }, (_, r) => {
    const vals = {};
    for (let c = 0; c < 50; c += 1) {
      vals[fields[c].field_uid] = c === 3 ? r + 1 : `orig_${r}_${c}`;
    }
    return { record_uid: `rec_${String(r).padStart(5, "0")}`, version: 1, position: r, values: vals };
  });

  const server = http.createServer((req, res) => {
    const u = new URL(req.url || "/", "http://127.0.0.1");
    if (u.pathname === "/favicon.ico") {
      res.writeHead(204);
      res.end();
      return;
    }
    if (req.method === "POST" && u.pathname === "/api/v1/auth/login") {
      res.writeHead(200, {
        "Content-Type": "application/json",
        "Set-Cookie": "nk_session=mock-t156-sess; Path=/; HttpOnly",
      });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (req.method === "GET" && u.pathname === "/api/v1/auth/status") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ authenticated: true, csrf_token: "mock-csrf-156", locale: "zh-CN" }));
      return;
    }
    if (req.method === "POST" && u.pathname === "/api/v1/auth/locale") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (req.method === "GET" && u.pathname === "/api/v1/projects/proj156/tables") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          tables: [{ table_uid: "tbl156", name: "T156 100k Table", schema_version: 1, record_count: records.length }],
        }),
      );
      return;
    }
    if (req.method === "GET" && u.pathname === "/api/v1/projects/proj156/tables/tbl156") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          table: {
            table_uid: "tbl156",
            name: "T156 100k Table",
            schema_version: 1,
            record_count: records.length,
            fields,
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && u.pathname === "/api/v1/projects/proj156/tables/tbl156/fields") {
      res.writeHead(405, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "method not allowed" }));
      return;
    }
    if (req.method === "GET" && u.pathname === "/api/v1/projects/proj156/tables/tbl156/records") {
      const limit = Math.min(200, Math.max(1, Number(u.searchParams.get("limit") || 50)));
      const offset = Math.max(0, Number(u.searchParams.get("cursor") || 0));
      const slice = records.slice(offset, offset + limit);
      const nextOffset = offset + slice.length;
      const hasMore = nextOffset < records.length;
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          records: slice,
          has_more: hasMore,
          next_cursor: hasMore ? String(nextOffset) : null,
        }),
      );
      return;
    }
    if (req.method === "POST" && u.pathname === "/api/v1/projects/proj156/tables/tbl156/records/batch") {
      let body = "";
      req.on("data", (c) => (body += c));
      req.on("end", () => {
        const parsed = JSON.parse(body || "{}");
        const updated = [];
        for (const item of parsed.items || []) {
          if (item.op === "update") {
            const target = records.find((r) => r.record_uid === item.record_uid);
            if (target) {
              Object.assign(target.values, item.values || {});
              target.version += 1;
              updated.push(target);
            }
          }
        }
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ batch: { table_uid: "tbl156", schema_version: 1, created: [], updated, deleted_record_uids: [] } }));
      });
      return;
    }
    if (req.method === "GET" && u.pathname === "/projects/proj156/tables") {
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><html lang="zh-CN"><head><style>
        #vp { height: 420px; width: 960px; overflow: auto; border: 1px solid #ccc; position: relative; }
        .row { height: 40px; display: flex; }
        .cell { min-width: 120px; border-right: 1px solid #eee; padding: 4px; }
        #pasteModal { display: none; position: fixed; inset: 40px; background: #fff; border: 2px solid #333; padding: 12px; z-index: 9; }
      </style></head><body>
      <main data-testid="virtual-table-grid">
        <div>
          <button id="undoBtn" data-testid="grid-undo-btn" disabled>Undo</button>
          <button id="pasteBtn" data-testid="grid-paste-btn">Paste</button>
          <button id="loadMoreBtn" data-testid="grid-load-more-btn">Load More</button>
        </div>
        <div id="pasteModal" data-testid="grid-paste-modal">
          <textarea id="pasteTa" data-testid="grid-paste-textarea"></textarea>
          <p id="pasteSummary" data-testid="grid-paste-summary"></p>
          <button id="pasteCancel" data-testid="grid-paste-cancel-btn">Cancel</button>
          <button id="pasteCommit" data-testid="grid-paste-commit-btn" disabled>Commit</button>
        </div>
        <div id="vp" data-testid="grid-viewport" role="grid">
          <div id="body"></div>
        </div>
      </main>
      <script>
        (async () => {
          const fields = (await (await fetch("/api/v1/projects/proj156/tables/tbl156")).json()).table.fields;
          let loaded = [];
          let nextCursor = null;
          let hasMore = true;
          let loading = false;
          let undoStack = [];
          let parsedMatrix = [];

          const vp = document.getElementById("vp");
          const bodyEl = document.getElementById("body");

          function renderRows() {
            const start = Math.max(0, Math.floor(vp.scrollTop / 40) - 2);
            const end = Math.min(loaded.length, start + 24);
            bodyEl.style.height = (loaded.length * 40) + "px";
            bodyEl.innerHTML = "";
            for (let i = start; i < end; i++) {
              const rec = loaded[i];
              const row = document.createElement("div");
              row.className = "row";
              row.setAttribute("role", "row");
              row.setAttribute("data-testid", "grid-row-" + rec.record_uid);
              row.style.position = "absolute";
              row.style.top = (i * 40) + "px";
              for (let c = 0; c < Math.min(8, fields.length); c++) {
                const f = fields[c];
                const cell = document.createElement("div");
                cell.className = "cell";
                cell.setAttribute("role", "gridcell");
                cell.setAttribute("data-testid", "grid-cell-" + rec.record_uid + "-" + f.field_uid);
                cell.textContent = String(rec.values[f.field_uid] ?? "");
                cell.addEventListener("dblclick", () => {
                  cell.innerHTML = "";
                  const inp = document.createElement("input");
                  inp.setAttribute("data-grid-cell-editor", "true");
                  inp.value = String(rec.values[f.field_uid] ?? "");
                  inp.addEventListener("keydown", (ev) => {
                    if (ev.key === "Escape") renderRows();
                  });
                  cell.appendChild(inp);
                  inp.focus();
                });
                row.appendChild(cell);
              }
              bodyEl.appendChild(row);
            }
          }

          async function loadPage() {
            if (loading || !hasMore) return;
            loading = true;
            try {
              const q = nextCursor ? ("?limit=50&cursor=" + encodeURIComponent(nextCursor)) : "?limit=50";
              const pg = await (await fetch("/api/v1/projects/proj156/tables/tbl156/records" + q)).json();
              loaded = loaded.concat(pg.records || []);
              nextCursor = pg.next_cursor;
              hasMore = Boolean(pg.has_more);
              renderRows();
            } finally {
              loading = false;
            }
          }

          vp.addEventListener("scroll", () => {
            renderRows();
            if (vp.scrollTop + vp.clientHeight >= loaded.length * 40 - 160) void loadPage();
          });
          document.getElementById("loadMoreBtn").addEventListener("click", () => void loadPage());

          const modal = document.getElementById("pasteModal");
          const ta = document.getElementById("pasteTa");
          const summary = document.getElementById("pasteSummary");
          const commitBtn = document.getElementById("pasteCommit");
          const undoBtn = document.getElementById("undoBtn");

          document.getElementById("pasteBtn").addEventListener("click", () => {
            ta.value = "";
            parsedMatrix = [];
            summary.textContent = "0 rows x 0 cols (0 valid)";
            commitBtn.disabled = true;
            modal.style.display = "block";
          });
          ta.addEventListener("input", () => {
            const lines = ta.value.split(/\\r?\\n/).filter(Boolean);
            parsedMatrix = lines.map((l) => l.split("\\t"));
            const rows = parsedMatrix.length;
            const cols = rows > 0 ? parsedMatrix[0].length : 0;
            const valid = Math.min(rows, loaded.length) * Math.min(cols, fields.length);
            summary.textContent = rows + " rows x " + cols + " cols (" + valid + " valid, 0 issues)";
            commitBtn.disabled = valid === 0;
          });
          document.getElementById("pasteCancel").addEventListener("click", () => {
            modal.style.display = "none";
          });
          commitBtn.addEventListener("click", async () => {
            const ops = [];
            const prevOps = [];
            for (let r = 0; r < Math.min(parsedMatrix.length, loaded.length); r++) {
              const rec = loaded[r];
              const vals = {};
              const oldVals = {};
              for (let c = 0; c < Math.min(parsedMatrix[r].length, fields.length); c++) {
                const f = fields[c];
                oldVals[f.field_uid] = rec.values[f.field_uid];
                vals[f.field_uid] = f.field_type === "integer" ? Number(parsedMatrix[r][c]) : parsedMatrix[r][c];
              }
              ops.push({ op: "update", record_uid: rec.record_uid, values: vals, expected_version: rec.version });
              prevOps.push({ op: "update", record_uid: rec.record_uid, values: oldVals });
            }
            const resp = await fetch("/api/v1/projects/proj156/tables/tbl156/records/batch", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ expected_schema_version: 1, items: ops }),
            });
            const data = await resp.json();
            for (const u of data.batch.updated || []) {
              const idx = loaded.findIndex((x) => x.record_uid === u.record_uid);
              if (idx >= 0) loaded[idx] = u;
            }
            undoStack.push(prevOps);
            undoBtn.disabled = false;
            modal.style.display = "none";
            renderRows();
          });
          undoBtn.addEventListener("click", async () => {
            const prevOps = undoStack.pop();
            if (!prevOps) return;
            const resp = await fetch("/api/v1/projects/proj156/tables/tbl156/records/batch", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ expected_schema_version: 1, items: prevOps }),
            });
            const data = await resp.json();
            for (const u of data.batch.updated || []) {
              const idx = loaded.findIndex((x) => x.record_uid === u.record_uid);
              if (idx >= 0) loaded[idx] = u;
            }
            undoBtn.disabled = undoStack.length === 0;
            renderRows();
          });

          await loadPage();
        })();
      </script></body></html>`);
      return;
    }
    res.writeHead(404);
    res.end("not found");
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const outPath = path.join(os.tmpdir(), `nk-t156-browser-test-${Date.now()}.json`);

  try {
    const report = await runT156BrowserGridBench({
      baseUrl: `http://127.0.0.1:${port}`,
      username: "t156owner",
      password: "ephem-mock-t156-password",
      projectUid: "proj156",
      tableUid: "tbl156",
      egoPath,
      scrollJumps: 5,
      inputSamples: 110,
      pasteCells: 10000,
      out: outPath,
    });
    assert.equal(report.ok, true);
    assert.equal(report.total_checks, 5);
    assert.equal(report.first_screen_load_ms, report.table_first_screen_warm_cache_ms);
    assert.ok(report.cold_tunnel_first_screen_ms >= 0);
    assert.ok(Array.isArray(report.cold_tunnel_request_timings) && report.cold_tunnel_request_timings.length > 0);
    assert.ok(Array.isArray(report.warm_cache_request_timings) && report.warm_cache_request_timings.length > 0);
    assert.ok(report.virtual_scroll.total_rows_fetched < 5000);
    assert.ok(report.virtual_scroll.max_rendered_dom_rows <= 200);
    assert.ok(report.input_feedback.count >= 105);
    assert.ok(report.input_feedback.p95 <= T156_BROWSER_THRESHOLDS.input_feedback_p95_max_ms);
    assert.equal(report.paste_10k_ui.total_cells, 10000);
    assert.equal(report.paste_10k_ui.preview_zero_writes, true);
    assert.equal(report.paste_10k_ui.cancel_unchanged, true);
    assert.equal(report.paste_10k_ui.commit_verified, true);
    assert.equal(report.paste_10k_ui.undo_restored, true);
    assert.equal(report.paste_10k_ui.row_count_preserved, true);
    assert.ok(fs.existsSync(outPath));
    assert.ok(!fs.readFileSync(outPath, "utf8").includes("ephem-mock-t156-password"));
  } finally {
    await new Promise((resolve) => server.close(resolve));
    fs.rmSync(outPath, { force: true });
  }
});

test("T156 orchestrator: arg parser, config, and 9-check Native/Container PRD threshold evaluator", () => {
  const args = parseT156BenchArgs([
    "--deployment",
    "container",
    "--out",
    ".nk-work/T156/container.json",
    "--browser-out",
    ".nk-work/T156/browser-container.json",
  ]);
  assert.equal(args.deployment, "container");
  assert.equal(args.smoke, false);
  assert.equal(args.out, ".nk-work/T156/container.json");
  assert.equal(args.browserOut, ".nk-work/T156/browser-container.json");

  const fullCfg = buildT156Config(false);
  assert.equal(fullCfg.rows, 100000);
  assert.equal(fullCfg.searchObjects, 100000);
  assert.equal(fullCfg.minApiSamples, 110);
  assert.equal(fullCfg.pasteCells, 10000);

  const makeValid = (deployment = "native") => ({
    deployment,
    cfg: fullCfg,
    seedSummary: {
      ok: true,
      rows_total: 100000,
      fields_count: 50,
      indexed_fields_count: 5,
      search_objects_total: 100000,
    },
    benchApi: {
      ok: true,
      table_first_screen: { ok: true, ok_count: 110, error_count: 0, timeout_count: 0, latency_ms: { p95: 190.4 } },
      indexed_filter_sort: { ok: true, ok_count: 110, error_count: 0, timeout_count: 0, latency_ms: { p95: 220.8 } },
      paste_10k_cells: { ok: true, total_cells: 10000 },
      fts5_search_100k: { ok: true, ok_count: 110, error_count: 0, timeout_count: 0, latency_ms: { p95: 245.1 } },
      update_searchable: { ok: true, elapsed_ms: 480 },
      revocation_denial: { ok: true, pre_revoke_hits: 3, post_revoke_hits: 0 },
    },
    browserBench: {
      ok: true,
      first_screen_load_ms: 920,
      virtual_scroll: { total_rows_fetched: 300 },
      input_feedback: { count: 110, p95: 16.5 },
      paste_10k_ui: { undo_restored: true },
    },
    sampler: {
      summary: {
        sample_count: 120,
        rss_mib_max: 92.4,
        hwm_mib_peak: 108.0,
        cgroup_memory_peak_mib: 112.0,
        swap_used_mib_max: 0,
      },
    },
  });

  const okNat = evaluateT156Report(makeValid("native"));
  assert.equal(okNat.ok, true);
  assert.equal(okNat.checks.length, 9);

  const okCtr = evaluateT156Report(makeValid("container"));
  assert.equal(okCtr.ok, true);
  assert.equal(okCtr.checks.length, 9);

  const breachCases = [
    ["rows < 100000", (d) => (d.seedSummary.rows_total = 99999)],
    ["search objects < 100000", (d) => (d.seedSummary.search_objects_total = 99999)],
    ["first screen p95 > 3000ms", (d) => (d.benchApi.table_first_screen.latency_ms.p95 = 3000.1)],
    ["filter/sort p95 > 2000ms", (d) => (d.benchApi.indexed_filter_sort.latency_ms.p95 = 2000.1)],
    ["paste 10k api failed", (d) => (d.benchApi.paste_10k_cells.ok = false)],
    ["fts5 p95 > 2000ms", (d) => (d.benchApi.fts5_search_100k.latency_ms.p95 = 2000.1)],
    ["update searchable > 60s", (d) => (d.benchApi.update_searchable.elapsed_ms = T156_THRESHOLDS.update_searchable_max_ms + 1)],
    ["revocation leaked hits > 0", (d) => (d.benchApi.revocation_denial.post_revoke_hits = 1)],
    ["browser input p95 > 100ms", (d) => (d.browserBench.input_feedback.p95 = 100.5)],
    ["RSS > 192 MiB", (d) => (d.sampler.summary.rss_mib_max = 192.1)],
    ["Swap > 0", (d) => (d.sampler.summary.swap_used_mib_max = 0.5)],
  ];
  for (const [label, mutate] of breachCases) {
    const inp = makeValid("native");
    mutate(inp);
    assert.equal(evaluateT156Report(inp).ok, false, `Expected failure for: ${label}`);
  }
});
