import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";

import {
  T155_FIRSTSCREEN_BUDGETS,
  brotliSizeOf,
  classifyAssetUrl,
  evaluateFirstScreenPage,
  parseFirstScreenArgs,
  runFirstScreenAudit,
} from "./nk-t155-firstscreen-audit.mjs";
import {
  T155_THRESHOLDS,
  buildPhaseConfig,
  evaluateT155BaselineReport,
  parseT155BenchArgs,
} from "./nk-t155-baseline-bench.mjs";
import { resolveDefaultEgoPath } from "./nk-t153-ego-browser-drill.mjs";

test("T155 first-screen helpers: arg parser, brotli sizing, URL classification, and budget evaluator", () => {
  const args = parseFirstScreenArgs([
    "--base-url",
    "http://127.0.0.1:18080",
    "--username",
    "admin_u",
    "--password",
    "ephem-pw-1",
    "--project-uid",
    "proj-1",
    "--idle-observe-secs",
    "2",
    "--out",
    ".nk-work/T155/fs.json",
  ]);
  assert.equal(args.baseUrl, "http://127.0.0.1:18080");
  assert.equal(args.username, "admin_u");
  assert.equal(args.projectUid, "proj-1");
  assert.equal(args.idleObserveSecs, 2);
  assert.equal(args.out, ".nk-work/T155/fs.json");

  assert.equal(brotliSizeOf(""), 0);
  const rawJs = "export const hello = 'nookrel';\n".repeat(400);
  const brLen = brotliSizeOf(rawJs);
  assert.ok(brLen > 0 && brLen < rawJs.length / 5);

  const origin = "http://127.0.0.1:18080";
  assert.equal(
    classifyAssetUrl({ url: `${origin}/assets/index-abc.js`, contentType: "application/javascript", pageOrigin: origin }).kind,
    "js",
  );
  assert.equal(
    classifyAssetUrl({ url: `${origin}/assets/app-abc.css`, contentType: "text/css", pageOrigin: origin }).kind,
    "css",
  );
  assert.equal(
    classifyAssetUrl({ url: `${origin}/assets/logo.svg`, contentType: "image/svg+xml", pageOrigin: origin }).kind,
    "icon",
  );
  assert.equal(
    classifyAssetUrl({ url: `${origin}/api/v1/events/stream`, contentType: "text/event-stream", pageOrigin: origin }).isSse,
    true,
  );
  assert.equal(
    classifyAssetUrl({ url: "https://fonts.googleapis.com/css2?family=Inter", contentType: "text/css", pageOrigin: origin }).isExternalFont,
    true,
  );
  assert.equal(
    classifyAssetUrl({ url: `${origin}/assets/prosemirror-chunk.js`, contentType: "application/javascript", pageOrigin: origin }).isHeavyEditor,
    true,
  );
  assert.equal(
    classifyAssetUrl({ url: `${origin}/assets/univer-workbook.wasm`, contentType: "application/wasm", pageOrigin: origin }).isHeavyEditor,
    true,
  );
  // API JSON endpoint containing "workbooks" must NOT be falsely flagged as a heavy editor asset!
  assert.equal(
    classifyAssetUrl({
      url: `${origin}/api/v1/projects/proj-1/workbooks`,
      contentType: "application/json",
      pageOrigin: origin,
    }).isHeavyEditor,
    false,
  );
  assert.equal(
    classifyAssetUrl({ url: `${origin}/assets/echarts-bundle.js`, contentType: "application/javascript", pageOrigin: origin }).isFullChart,
    true,
  );
  assert.equal(
    classifyAssetUrl({ url: `${origin}/api/v1/ai/chat`, contentType: "application/json", pageOrigin: origin }).isUnauthorizedModel,
    true,
  );

  // Valid login & project_home measurements pass all 9 checks each
  const validLogin = {
    html_lang: "zh-CN",
    js_brotli_bytes: 28000,
    css_brotli_bytes: 12000,
    icons_brotli_bytes: 2400,
    external_fonts_count: 0,
    heavy_editors_count: 0,
    full_charts_count: 0,
    polling_requests_during_15s_idle: 0,
    unauthorized_model_calls: 0,
  };
  const okLogin = evaluateFirstScreenPage("login", "zh-CN", validLogin);
  assert.equal(okLogin.ok, true);
  assert.equal(okLogin.checks.length, 9);

  const validHome = { ...validLogin, html_lang: "en", js_brotli_bytes: 95000 };
  assert.equal(evaluateFirstScreenPage("project_home", "en", validHome).ok, true);

  // Every individual budget violation is caught
  assert.equal(
    evaluateFirstScreenPage("login", "zh-CN", {
      ...validLogin,
      js_brotli_bytes: T155_FIRSTSCREEN_BUDGETS.login_js_brotli_max_bytes + 1,
    }).ok,
    false,
  );
  assert.equal(
    evaluateFirstScreenPage("project_home", "en", {
      ...validHome,
      js_brotli_bytes: T155_FIRSTSCREEN_BUDGETS.project_home_js_brotli_max_bytes + 1,
    }).ok,
    false,
  );
  assert.equal(
    evaluateFirstScreenPage("login", "zh-CN", {
      ...validLogin,
      css_brotli_bytes: T155_FIRSTSCREEN_BUDGETS.css_brotli_max_bytes + 1,
    }).ok,
    false,
  );
  assert.equal(
    evaluateFirstScreenPage("login", "zh-CN", {
      ...validLogin,
      icons_brotli_bytes: T155_FIRSTSCREEN_BUDGETS.icons_brotli_max_bytes + 1,
    }).ok,
    false,
  );
  assert.equal(evaluateFirstScreenPage("login", "zh-CN", { ...validLogin, html_lang: "en" }).ok, false);
  assert.equal(evaluateFirstScreenPage("login", "zh-CN", { ...validLogin, external_fonts_count: 1 }).ok, false);
  assert.equal(evaluateFirstScreenPage("login", "zh-CN", { ...validLogin, heavy_editors_count: 1 }).ok, false);
  assert.equal(evaluateFirstScreenPage("login", "zh-CN", { ...validLogin, full_charts_count: 1 }).ok, false);
  assert.equal(
    evaluateFirstScreenPage("login", "zh-CN", { ...validLogin, polling_requests_during_15s_idle: 1 }).ok,
    false,
  );
  assert.equal(evaluateFirstScreenPage("login", "zh-CN", { ...validLogin, unauthorized_model_calls: 1 }).ok, false);
});

test("T155 first-screen real local ego (lite) audit against mock Brotli bilingual server", async () => {
  const egoPath = resolveDefaultEgoPath();
  assert.ok(fs.existsSync(egoPath), `Expected EC-21 ego (lite) binary at ${egoPath}`);

  let activeLocale = "zh-CN";
  const jsPayload = Buffer.from(
    "window.__nk_ready = true; console.info('nookrel firstscreen ok');",
    "utf8",
  );
  const jsBr = zlib.brotliCompressSync(jsPayload);
  const cssBr = zlib.brotliCompressSync(Buffer.from("body { font-family: system-ui; margin: 0; }", "utf8"));
  const sseSockets = new Set();

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    if (req.method === "POST" && url.pathname === "/api/v1/auth/login") {
      res.writeHead(200, {
        "Content-Type": "application/json",
        "Set-Cookie": "nk_session=mock-sess-token; Path=/; HttpOnly",
      });
      res.end(JSON.stringify({ ok: true, csrf_token: "mock-csrf-1" }));
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/v1/auth/locale") {
      let body = "";
      req.on("data", (c) => (body += c));
      req.on("end", () => {
        try {
          const parsed = JSON.parse(body || "{}");
          if (parsed.locale) activeLocale = parsed.locale;
        } catch {
          // ignore
        }
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ ok: true, locale: activeLocale }));
      });
      return;
    }
    if (url.pathname === "/assets/app.js") {
      res.writeHead(200, {
        "Content-Type": "application/javascript; charset=utf-8",
        "Content-Encoding": "br",
        "Content-Length": String(jsBr.length),
      });
      res.end(jsBr);
      return;
    }
    if (url.pathname === "/assets/app.css") {
      res.writeHead(200, {
        "Content-Type": "text/css; charset=utf-8",
        "Content-Encoding": "br",
        "Content-Length": String(cssBr.length),
      });
      res.end(cssBr);
      return;
    }
    if (url.pathname === "/api/v1/events/stream") {
      // Simulate real SSE stream to verify idle-polling detector ignores SSE!
      res.writeHead(200, {
        "Content-Type": "text/event-stream",
        "Cache-Control": "no-cache",
        Connection: "keep-alive",
      });
      res.write(": ping\n\n");
      sseSockets.add(res);
      req.on("close", () => sseSockets.delete(res));
      return;
    }
    if (url.pathname === "/") {
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><html lang="zh-CN"><head>
        <link rel="stylesheet" href="/assets/app.css" />
        <script>
          const loc = localStorage.getItem("nookrel.guest.locale") || "zh-CN";
          document.documentElement.lang = loc;
        </script>
      </head><body><main><form><h1>Nookrel</h1></form><svg width="16" height="16"><circle cx="8" cy="8" r="6"/></svg></main>
        <script type="module" src="/assets/app.js"></script>
      </body></html>`);
      return;
    }
    if (url.pathname.startsWith("/projects/")) {
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><html lang="${activeLocale}"><head>
        <link rel="stylesheet" href="/assets/app.css" />
      </head><body><main data-testid="project-workspace"><h1>Project Home</h1></main>
        <script type="module" src="/assets/app.js"></script>
        <script>new EventSource("/api/v1/events/stream");</script>
      </body></html>`);
      return;
    }
    res.writeHead(404);
    res.end("not found");
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const outPath = path.join(os.tmpdir(), `nk-t155-fs-test-${Date.now()}.json`);

  try {
    const report = await runFirstScreenAudit({
      baseUrl: `http://127.0.0.1:${port}`,
      username: "mock_admin",
      password: "ephem-mock-password-42",
      projectUid: "proj-mock-1",
      egoPath,
      idleObserveSecs: 1,
      out: outPath,
    });
    assert.equal(report.ok, true);
    assert.equal(report.pages.length, 4);
    assert.equal(report.total_checks, 36);
    assert.deepEqual(
      report.pages.map((p) => `${p.page_type}:${p.locale}:${p.html_lang}`),
      [
        "login:zh-CN:zh-CN",
        "project_home:zh-CN:zh-CN",
        "login:en:en",
        "project_home:en:en",
      ],
    );
    for (const p of report.pages) {
      assert.ok(p.js_brotli_bytes > 0 && p.js_brotli_bytes <= T155_FIRSTSCREEN_BUDGETS.login_js_brotli_max_bytes);
      assert.equal(p.polling_requests_during_15s_idle, 0);
    }
    assert.ok(fs.existsSync(outPath));
    const saved = fs.readFileSync(outPath, "utf8");
    assert.ok(!saved.includes("ephem-mock-password-42"), "Report must never leak password");
  } finally {
    for (const s of sseSockets) {
      try {
        s.end();
      } catch {
        // ignore
      }
    }
    await new Promise((resolve) => server.close(resolve));
    fs.rmSync(outPath, { force: true });
  }
});

test("T155 baseline orchestrator: arg parser, phase config, and 7-phase PRD threshold evaluator", () => {
  const args = parseT155BenchArgs([
    "--deployment",
    "native",
    "--smoke",
    "--out",
    ".nk-work/T155/native-smoke.json",
    "--firstscreen-out",
    ".nk-work/T155/fs-smoke.json",
  ]);
  assert.equal(args.deployment, "native");
  assert.equal(args.smoke, true);
  assert.equal(args.checkpointDir, ".nk-work/T155/checkpoints/native");
  assert.equal(args.out, ".nk-work/T155/native-smoke.json");

  const fullCfg = buildPhaseConfig(false);
  assert.equal(fullCfg.coldStartRuns, 10);
  assert.equal(fullCfg.idleDurationSecs, 600);
  assert.equal(fullCfg.daily1uDurationSecs, 1800);
  assert.equal(fullCfg.daily5uDurationSecs, 1800);
  assert.equal(fullCfg.mixedDurationSecs, 1800);
  assert.equal(fullCfg.mixedMembers, 100);
  assert.equal(fullCfg.mixedProjects, 100);
  assert.equal(fullCfg.mixedActive, 30);
  assert.equal(fullCfg.minMixedSamples, 100);

  const smokeCfg = buildPhaseConfig(true);
  assert.equal(smokeCfg.coldStartRuns, 2);
  assert.equal(smokeCfg.minDailySamples, 10);
  assert.equal(smokeCfg.minMixedSamples, 10);

  const makeValidInputs = (deployment = "native") => ({
    deployment,
    cfg: fullCfg,
    topology: {
      app_process_count: 1,
      listening_ports_count: 1,
      external_service_processes: 0,
      docker_amd64_bytes: 57428000,
      docker_arm64_bytes: 56925000,
    },
    coldStarts: {
      runs_ms: [420, 435, 410, 440, 425, 430, 415, 445, 428, 432],
    },
    idleSampler: {
      summary: {
        sample_count: 600,
        rss_mib_max: 18.4,
        cpu_pct_avg: 0.04,
        swap_used_mib_max: 0,
      },
    },
    firstScreen: {
      ok: true,
      total_checks: 36,
      pages: [{}, {}, {}, {}],
    },
    daily1uSampler: {
      summary: { rss_mib_max: 28.5, hwm_mib_peak: 30.1, swap_used_mib_max: 0 },
    },
    daily1uWorkload: {
      ok: true,
      reads: { ok_count: 600, latency_ms: { p95: 190 } },
      writes: { ok_count: 300, latency_ms: { p95: 250 } },
      combined: { total_requests: 900, ok_count: 900, error_count: 0, timeout_count: 0 },
    },
    daily5uSampler: {
      summary: { rss_mib_max: 44.2, hwm_mib_peak: 47.8, swap_used_mib_max: 0 },
    },
    daily5uWorkload: {
      ok: true,
      reads: { ok_count: 1800, latency_ms: { p95: 240 } },
      writes: { ok_count: 900, latency_ms: { p95: 340 } },
      combined: { total_requests: 2700, ok_count: 2700, error_count: 0, timeout_count: 0 },
    },
    mixedSampler: {
      summary: { rss_mib_max: 88.0, hwm_mib_peak: 95.4, swap_used_mib_max: 0 },
    },
    mixedWorkload: {
      ok: true,
      reads: { ok_count: 2700, latency_ms: { p95: 310.5 } },
      writes: { ok_count: 900, latency_ms: { p95: 520.2 } },
      combined: { total_requests: 3600, ok_count: 3600, error_count: 0, timeout_count: 0 },
      auth_probes: { total: 60, denied_ok: 60, auth_bypass_count: 0, error_count: 0 },
      idempotency_probes: { total: 30, conflict_rejected_ok: 30, duplicate_commit_count: 0, error_count: 0 },
      readback_audit: {
        checked_count: 120,
        missing_count: 0,
        mismatch_count: 0,
        data_loss_count: 0,
        duplicate_commit_count: 0,
      },
    },
  });

  // Both Native and Container valid 7-phase runs pass 7/7 checks
  const okNative = evaluateT155BaselineReport(makeValidInputs("native"));
  assert.equal(okNative.ok, true);
  assert.equal(okNative.checks.length, 7);

  const okCtr = evaluateT155BaselineReport(makeValidInputs("container"));
  assert.equal(okCtr.ok, true);
  assert.equal(okCtr.checks.length, 7);

  // Catch every PRD §14.2 threshold breach:
  const cases = [
    ["image > 80 MiB", (d) => (d.topology.docker_amd64_bytes = T155_THRESHOLDS.max_compressed_image_bytes + 1)],
    ["ext service > 0", (d) => (d.topology.external_service_processes = 1)],
    ["cold start > 2000ms", (d) => (d.coldStarts.runs_ms[9] = 2001)],
    ["idle RSS > 35 MiB", (d) => (d.idleSampler.summary.rss_mib_max = 35.1)],
    ["idle CPU > 0.5%", (d) => (d.idleSampler.summary.cpu_pct_avg = 0.51)],
    ["idle Swap > 0", (d) => (d.idleSampler.summary.swap_used_mib_max = 1.0)],
    ["firstScreen failed", (d) => (d.firstScreen.ok = false)],
    ["daily 1u RSS > 80 MiB", (d) => (d.daily1uSampler.summary.rss_mib_max = 80.1)],
    ["daily 1u error > 0", (d) => (d.daily1uWorkload.combined.error_count = 1)],
    ["daily 5u RSS > 128 MiB", (d) => (d.daily5uSampler.summary.rss_mib_max = 128.1)],
    ["daily 5u timeout > 0", (d) => (d.daily5uWorkload.combined.timeout_count = 1)],
    ["mixed read p95 > 800ms", (d) => (d.mixedWorkload.reads.latency_ms.p95 = 800.1)],
    ["mixed write p95 > 1500ms", (d) => (d.mixedWorkload.writes.latency_ms.p95 = 1500.1)],
    ["mixed samples < 100", (d) => (d.mixedWorkload.writes.ok_count = 99)],
    ["auth bypass > 0", (d) => (d.mixedWorkload.auth_probes.auth_bypass_count = 1)],
    ["data loss > 0", (d) => (d.mixedWorkload.readback_audit.data_loss_count = 1)],
    ["duplicate commit > 0", (d) => (d.mixedWorkload.readback_audit.duplicate_commit_count = 1)],
    ["mixed swap > 0", (d) => (d.mixedSampler.summary.swap_used_mib_max = 0.5)],
  ];
  for (const [label, mutate] of cases) {
    const inp = makeValidInputs("native");
    mutate(inp);
    const res = evaluateT155BaselineReport(inp);
    assert.equal(res.ok, false, `Expected failure for: ${label}`);
  }
});
