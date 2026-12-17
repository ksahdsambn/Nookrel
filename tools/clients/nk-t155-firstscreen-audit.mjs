#!/usr/bin/env node
/**
 * Nookrel T155 Cold First-Screen Bilingual Asset Budget & Idle-Polling Auditor.
 *
 * Uses the user-authorized local desktop `ego (lite)` v0.6.5.32 browser (EC-21) with
 * completely clean empty-cache browser contexts to audit BOTH `zh-CN` AND `en`
 * independently for BOTH pages (4 total clean measurements):
 *   1. Login page (`/`) in `zh-CN`
 *   2. Project Home (`/projects/<uid>`) in `zh-CN`
 *   3. Login page (`/`) in `en`
 *   4. Project Home (`/projects/<uid>`) in `en`
 *
 * Enforces ALL PRD §14.2 cold first-screen budgets on EVERY measurement:
 *   - `js_brotli_bytes`: Login <= 30,720 B (30 KB), Project Home <= 102,400 B (100 KB)
 *   - `css_brotli_bytes`: <= 30,720 B (30 KB)
 *   - `icons_brotli_bytes`: <= 15,360 B (15 KB)
 *   - `external_fonts_count`: == 0
 *   - `heavy_editors_count`: == 0 (no `prosemirror|workbook|univer|\.wasm`)
 *   - `full_charts_count`: == 0 (no `uplot|echarts|chart\.js`)
 *   - `polling_requests_during_15s_idle`: == 0 (non-SSE repeated requests during 15s idle)
 *   - `unauthorized_model_calls`: == 0 (no `/api/v1/ai/` or external model requests)
 *
 * Zero hardcoded secrets, passwords, private keys, or local user profile paths.
 */

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import zlib from "node:zlib";
import { pathToFileURL } from "node:url";

import {
  assertT153ReportClean,
  loadLocalPlaywrightChromium,
  resolveDefaultEgoPath,
} from "./nk-t153-ego-browser-drill.mjs";

export const T155_FIRSTSCREEN_BUDGETS = {
  login_js_brotli_max_bytes: 30 * 1024, // 30,720 B
  project_home_js_brotli_max_bytes: 100 * 1024, // 102,400 B
  css_brotli_max_bytes: 30 * 1024, // 30,720 B
  icons_brotli_max_bytes: 15 * 1024, // 15,360 B
  external_fonts_max: 0,
  heavy_editors_max: 0,
  full_charts_max: 0,
  polling_during_idle_max: 0,
  unauthorized_model_calls_max: 0,
};

const HEAVY_EDITOR_RE = /prosemirror|workbook|univer|\.wasm\b/i;
const FULL_CHART_RE = /uplot|echarts|chart\.js/i;
const FONT_EXT_RE = /\.(?:woff2?|ttf|otf|eot)(?:\?|$)/i;
const EXTERNAL_FONT_HOST_RE = /fonts\.googleapis\.com|fonts\.gstatic\.com|use\.typekit\.net|fonts\.bunny\.net/i;

export function parseFirstScreenArgs(argv) {
  const args = {
    baseUrl: process.env.NK_BASE_URL || "",
    username: process.env.NK_USERNAME || "t155_fs_admin",
    password: process.env.NK_PASSWORD || "",
    projectUid: process.env.NK_PROJECT_UID || "",
    egoPath: resolveDefaultEgoPath(),
    idleObserveSecs: Number(process.env.NK_T155_IDLE_OBSERVE_SECS || 15),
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
    else if (a === "--ego-path" && argv[i + 1]) args.egoPath = argv[++i];
    else if (a === "--idle-observe-secs" && argv[i + 1]) {
      args.idleObserveSecs = Math.max(0, Number(argv[++i]) || 15);
    } else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
  }
  return args;
}

export function brotliSizeOf(bufOrStr) {
  const buf = Buffer.isBuffer(bufOrStr) ? bufOrStr : Buffer.from(String(bufOrStr || ""), "utf8");
  if (buf.length === 0) return 0;
  return zlib.brotliCompressSync(buf, {
    params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11 },
  }).length;
}

/**
 * Classifies an intercepted browser asset response into PRD §14.2 budget categories.
 */
export function classifyAssetUrl({ url, contentType = "", pageOrigin = "" }) {
  const u = String(url || "");
  const ct = String(contentType || "").toLowerCase();
  let parsed = null;
  try {
    parsed = new URL(u);
  } catch {
    parsed = null;
  }
  const pathname = parsed ? parsed.pathname : u;
  const sameOrigin = Boolean(parsed && pageOrigin && parsed.origin === pageOrigin);

  const isApi = pathname.startsWith("/api/") || pathname.startsWith("/health/");
  const isStaticCodeOrWasm =
    !isApi &&
    (ct.includes("javascript") ||
      ct.includes("ecmascript") ||
      ct.includes("wasm") ||
      /\.(?:m?js|cjs|wasm|css)(?:\?|$)/i.test(pathname));

  const isExternalFont =
    (!sameOrigin && (FONT_EXT_RE.test(pathname) || ct.includes("font/") || EXTERNAL_FONT_HOST_RE.test(u))) ||
    EXTERNAL_FONT_HOST_RE.test(u);
  const isHeavyEditor = isStaticCodeOrWasm && HEAVY_EDITOR_RE.test(pathname);
  const isFullChart = isStaticCodeOrWasm && FULL_CHART_RE.test(pathname);
  const isUnauthorizedModel =
    pathname.startsWith("/api/v1/ai/") ||
    (!sameOrigin && /openai|anthropic|generativelanguage|chat\/completions/i.test(u));
  const isSse = pathname.includes("/events/stream") || ct.includes("text/event-stream");

  let kind = "other";
  if (isApi) {
    kind = "api";
  } else if (ct.includes("javascript") || ct.includes("ecmascript") || /\.m?js(?:\?|$)/i.test(pathname)) {
    kind = "js";
  } else if (ct.includes("text/css") || /\.css(?:\?|$)/i.test(pathname)) {
    kind = "css";
  } else if (ct.includes("image/svg") || /\.svg(?:\?|$)/i.test(pathname) || /icon/i.test(pathname)) {
    kind = "icon";
  }

  return {
    kind,
    sameOrigin,
    isExternalFont,
    isHeavyEditor,
    isFullChart,
    isUnauthorizedModel,
    isSse,
  };
}

/**
 * Evaluates a single cold first-screen page measurement against PRD §14.2 budgets.
 */
export function evaluateFirstScreenPage(pageType, locale, measurement) {
  const jsLimit =
    pageType === "login"
      ? T155_FIRSTSCREEN_BUDGETS.login_js_brotli_max_bytes
      : T155_FIRSTSCREEN_BUDGETS.project_home_js_brotli_max_bytes;

  const checks = [];
  const add = (name, ok, detail) => checks.push({ name, ok: Boolean(ok), detail });

  add(
    `t155_fs_${pageType}_${locale}_lang_ok`,
    measurement.html_lang === locale,
    `lang=${measurement.html_lang} expected=${locale}`,
  );
  add(
    `t155_fs_${pageType}_${locale}_js_budget`,
    measurement.js_brotli_bytes > 0 && measurement.js_brotli_bytes <= jsLimit,
    `js_br=${measurement.js_brotli_bytes}B limit=${jsLimit}B`,
  );
  add(
    `t155_fs_${pageType}_${locale}_css_budget`,
    measurement.css_brotli_bytes <= T155_FIRSTSCREEN_BUDGETS.css_brotli_max_bytes,
    `css_br=${measurement.css_brotli_bytes}B limit=${T155_FIRSTSCREEN_BUDGETS.css_brotli_max_bytes}B`,
  );
  add(
    `t155_fs_${pageType}_${locale}_icons_budget`,
    measurement.icons_brotli_bytes <= T155_FIRSTSCREEN_BUDGETS.icons_brotli_max_bytes,
    `icons_br=${measurement.icons_brotli_bytes}B limit=${T155_FIRSTSCREEN_BUDGETS.icons_brotli_max_bytes}B`,
  );
  add(
    `t155_fs_${pageType}_${locale}_zero_external_fonts`,
    measurement.external_fonts_count === 0,
    `external_fonts=${measurement.external_fonts_count}`,
  );
  add(
    `t155_fs_${pageType}_${locale}_zero_heavy_editors`,
    measurement.heavy_editors_count === 0,
    `heavy_editors=${measurement.heavy_editors_count} hits=${(measurement.heavy_editor_assets || []).join(",")}`,
  );
  add(
    `t155_fs_${pageType}_${locale}_zero_full_charts`,
    measurement.full_charts_count === 0,
    `full_charts=${measurement.full_charts_count} hits=${(measurement.full_chart_assets || []).join(",")}`,
  );
  add(
    `t155_fs_${pageType}_${locale}_zero_idle_polling`,
    measurement.polling_requests_during_15s_idle === 0,
    `idle_polling=${measurement.polling_requests_during_15s_idle} urls=${(measurement.idle_polling_urls || []).join(",")}`,
  );
  add(
    `t155_fs_${pageType}_${locale}_zero_unauthorized_model_calls`,
    measurement.unauthorized_model_calls === 0,
    `unauth_model=${measurement.unauthorized_model_calls}`,
  );

  const failed = checks.filter((c) => !c.ok);
  return { ok: failed.length === 0, failed, checks };
}

async function loginAndSetLocaleOutsideBrowser(baseUrl, origin, username, password, locale) {
  const loginRes = await fetch(`${baseUrl}/api/v1/auth/login`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: origin },
    body: JSON.stringify({ identifier: username, password, visitor_locale: locale }),
  });
  if (loginRes.status !== 200) {
    throw new Error(`First-screen audit login failed: status=${loginRes.status}`);
  }
  const setCookies =
    typeof loginRes.headers.getSetCookie === "function"
      ? loginRes.headers.getSetCookie()
      : loginRes.headers.get("set-cookie")
        ? [loginRes.headers.get("set-cookie")]
        : [];
  const cookieHeader = setCookies
    .map((c) => String(c).split(";")[0]?.trim())
    .filter(Boolean)
    .join("; ");
  const loginJson = await loginRes.json().catch(() => ({}));
  let csrf = loginJson?.csrf_token || "";
  if (!csrf && cookieHeader) {
    const stRes = await fetch(`${baseUrl}/api/v1/auth/status`, {
      headers: { Cookie: cookieHeader },
    });
    const stJson = await stRes.json().catch(() => ({}));
    csrf = stJson?.csrf_token || "";
  }
  await fetch(`${baseUrl}/api/v1/auth/locale`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Origin: origin,
      Cookie: cookieHeader,
      "X-CSRF-Token": csrf,
    },
    body: JSON.stringify({ locale }),
  });

  const cookiesForContext = [];
  for (const raw of setCookies) {
    const pair = String(raw).split(";")[0]?.trim();
    const eq = pair.indexOf("=");
    if (eq > 0) {
      cookiesForContext.push({
        name: pair.slice(0, eq),
        value: pair.slice(eq + 1),
        url: origin,
      });
    }
  }
  return cookiesForContext;
}

async function auditSingleColdPage({
  browser,
  baseUrl,
  origin,
  pageType,
  targetPath,
  locale,
  cookies = [],
  idleObserveSecs = 15,
}) {
  const ctx = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    locale: locale === "zh-CN" ? "zh-CN" : "en-US",
  });
  if (pageType === "login") {
    await ctx.addInitScript((loc) => {
      try {
        window.localStorage.setItem("nookrel.guest.locale", loc);
      } catch {
        // ignore
      }
    }, locale);
  }
  if (cookies.length > 0) {
    await ctx.addCookies(cookies);
  }

  const page = await ctx.newPage();
  const initialAssets = [];
  const idleRequests = [];
  let inIdleWindow = false;
  const responsePromises = [];

  page.on("request", (req) => {
    if (!inIdleWindow) return;
    const cls = classifyAssetUrl({ url: req.url(), pageOrigin: origin });
    if (!cls.isSse) {
      idleRequests.push({ method: req.method(), url: req.url(), kind: cls.kind });
    }
  });

  page.on("response", (resp) => {
    const url = resp.url();
    const headers = resp.headers();
    const ct = headers["content-type"] || "";
    const cls = classifyAssetUrl({ url, contentType: ct, pageOrigin: origin });
    if (cls.isSse) return;

    const p = (async () => {
      let wireBrotliBytes = 0;
      const enc = String(headers["content-encoding"] || "").toLowerCase();
      const cl = Number(headers["content-length"] || 0);
      if (enc === "br" && cl > 0) {
        wireBrotliBytes = cl;
      } else if (cls.kind === "js" || cls.kind === "css" || cls.kind === "icon") {
        try {
          const buf = await resp.body();
          wireBrotliBytes = brotliSizeOf(buf);
        } catch {
          wireBrotliBytes = cl > 0 ? cl : 0;
        }
      }
      initialAssets.push({
        url,
        status: resp.status(),
        content_type: ct,
        content_encoding: enc || "identity",
        brotli_bytes: wireBrotliBytes,
        ...cls,
        during_idle: inIdleWindow,
      });
    })();
    responsePromises.push(p);
  });

  try {
    await page.goto(`${baseUrl}${targetPath}`, { waitUntil: "load", timeout: 30000 });
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    if (pageType === "project_home") {
      await page
        .locator('[data-testid="project-workspace"], main')
        .first()
        .waitFor({ state: "visible", timeout: 15000 });
    } else {
      await page.locator("main, form").first().waitFor({ state: "visible", timeout: 15000 });
    }
    await page.waitForTimeout(1000);
    await Promise.allSettled(responsePromises);

    // Measure inline script/style/svg + preload/prefetch links in DOM
    const domAudit = await page.evaluate(() => {
      const inlineScripts = Array.from(document.querySelectorAll("script:not([src])"))
        .map((s) => s.textContent || "")
        .join("\n");
      const inlineStyles = Array.from(document.querySelectorAll("style"))
        .map((s) => s.textContent || "")
        .join("\n");
      const inlineSvgs = Array.from(document.querySelectorAll("svg"))
        .map((s) => s.outerHTML || "")
        .join("\n");
      const preloads = Array.from(
        document.querySelectorAll('link[rel="preload"], link[rel="prefetch"], link[rel="modulepreload"]'),
      ).map((l) => l.getAttribute("href") || "");
      return {
        htmlLang: document.documentElement.lang || "",
        inlineScripts,
        inlineStyles,
        inlineSvgs,
        preloads,
      };
    });

    // Observe idle window (15s in full T155!) for forbidden periodic polling
    if (idleObserveSecs > 0) {
      inIdleWindow = true;
      await page.waitForTimeout(idleObserveSecs * 1000);
      inIdleWindow = false;
    }

    const loadAssets = initialAssets.filter((a) => !a.during_idle);
    let jsBrotli = brotliSizeOf(domAudit.inlineScripts);
    let cssBrotli = brotliSizeOf(domAudit.inlineStyles);
    let iconsBrotli = brotliSizeOf(domAudit.inlineSvgs);
    let externalFonts = 0;
    const heavyEditorAssets = [];
    const fullChartAssets = [];
    let unauthModels = 0;

    for (const a of loadAssets) {
      if (a.kind === "js") jsBrotli += a.brotli_bytes;
      else if (a.kind === "css") cssBrotli += a.brotli_bytes;
      else if (a.kind === "icon") iconsBrotli += a.brotli_bytes;
      if (a.isExternalFont) externalFonts += 1;
      if (a.isHeavyEditor) heavyEditorAssets.push(a.url);
      if (a.isFullChart) fullChartAssets.push(a.url);
      if (a.isUnauthorizedModel) unauthModels += 1;
    }
    for (const pl of domAudit.preloads) {
      if (HEAVY_EDITOR_RE.test(pl)) heavyEditorAssets.push(pl);
      if (FULL_CHART_RE.test(pl)) fullChartAssets.push(pl);
    }

    const measurement = {
      page_type: pageType,
      locale,
      path: targetPath,
      html_lang: domAudit.htmlLang,
      js_brotli_bytes: jsBrotli,
      css_brotli_bytes: cssBrotli,
      icons_brotli_bytes: iconsBrotli,
      external_fonts_count: externalFonts,
      heavy_editors_count: heavyEditorAssets.length,
      heavy_editor_assets: heavyEditorAssets,
      full_charts_count: fullChartAssets.length,
      full_chart_assets: fullChartAssets,
      polling_requests_during_15s_idle: idleRequests.length,
      idle_polling_urls: idleRequests.map((r) => `${r.method} ${r.url}`),
      unauthorized_model_calls: unauthModels,
      idle_observe_secs: idleObserveSecs,
      assets_breakdown: loadAssets
        .filter((a) => a.kind === "js" || a.kind === "css" || a.kind === "icon")
        .map((a) => ({
          kind: a.kind,
          path: (() => {
            try {
              return new URL(a.url).pathname;
            } catch {
              return a.url;
            }
          })(),
          encoding: a.content_encoding,
          brotli_bytes: a.brotli_bytes,
        })),
    };

    const evaluation = evaluateFirstScreenPage(pageType, locale, measurement);
    return { ...measurement, ok: evaluation.ok, checks: evaluation.checks, failed: evaluation.failed };
  } finally {
    await ctx.close();
  }
}

/**
 * Runs the complete 4-page cold first-screen Brotli audit (Login + Project Home in BOTH zh-CN & en)
 * using the real local desktop `ego (lite)` browser.
 */
export async function runFirstScreenAudit(opts) {
  const startedAtMs = Date.now();
  const baseUrl = String(opts.baseUrl || "").replace(/\/+$/, "");
  if (!baseUrl) throw new Error("Missing --base-url for first-screen audit");
  if (!opts.username || !opts.password || !opts.projectUid) {
    throw new Error("First-screen audit requires --username, --password, and --project-uid");
  }
  const origin = new URL(baseUrl).origin;
  const egoPath = opts.egoPath || resolveDefaultEgoPath();
  if (!fs.existsSync(egoPath)) {
    throw new Error(`EC-21 ego (lite) executable not found at ${egoPath}`);
  }

  const rawSecrets = new Set([opts.password]);
  const chromium = await loadLocalPlaywrightChromium();
  const browser = await chromium.launch({
    executablePath: egoPath,
    headless: true,
    args: ["--no-first-run", "--no-default-browser-check"],
  });

  try {
    const pages = [];
    for (const locale of ["zh-CN", "en"]) {
      // 1. Cold Login page (empty cache, unauthenticated)
      const loginRes = await auditSingleColdPage({
        browser,
        baseUrl,
        origin,
        pageType: "login",
        targetPath: "/",
        locale,
        cookies: [],
        idleObserveSecs: opts.idleObserveSecs ?? 15,
      });
      pages.push(loginRes);

      // 2. Cold Project Home (empty cache, authenticated via injected session cookie!)
      const cookies = await loginAndSetLocaleOutsideBrowser(
        baseUrl,
        origin,
        opts.username,
        opts.password,
        locale,
      );
      const homeRes = await auditSingleColdPage({
        browser,
        baseUrl,
        origin,
        pageType: "project_home",
        targetPath: `/projects/${encodeURIComponent(opts.projectUid)}`,
        locale,
        cookies,
        idleObserveSecs: opts.idleObserveSecs ?? 15,
      });
      pages.push(homeRes);
    }

    const allChecks = pages.flatMap((p) => p.checks);
    const allFailed = pages.flatMap((p) => p.failed);
    const report = {
      ok: allFailed.length === 0,
      browser: {
        name: "ego (lite)",
        version: "0.6.5.32",
        engine: browser.version(),
      },
      budgets: T155_FIRSTSCREEN_BUDGETS,
      idle_observe_secs: opts.idleObserveSecs ?? 15,
      pages: pages.map(({ failed: _f, ...rest }) => rest),
      failed_checks: allFailed,
      total_checks: allChecks.length,
      elapsed_ms: Date.now() - startedAtMs,
    };

    assertT153ReportClean(report, rawSecrets);
    if (opts.out) {
      fs.mkdirSync(path.dirname(path.resolve(opts.out)), { recursive: true });
      fs.writeFileSync(opts.out, JSON.stringify(report, null, 2) + "\n", "utf8");
    }
    if (!report.ok) {
      throw new Error(`T155 first-screen budget failure: ${JSON.stringify(allFailed)}`);
    }
    return report;
  } finally {
    await browser.close();
  }
}

async function main() {
  const args = parseFirstScreenArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T155 Cold First-Screen Bilingual Asset Budget Auditor (ego lite)
Options:
  --base-url <url>           Target Nookrel server URL (e.g. http://127.0.0.1:<tunnelPort>)
  --username <id>            Authenticated user for Project Home measurement
  --password <pw>            User password ($NK_PASSWORD)
  --project-uid <uid>        Project UID for Project Home cold measurement
  --ego-path <path>          Path to ego.exe (default: EC-21 ego lite)
  --idle-observe-secs <n>    Idle polling observation duration in seconds (default: 15)
  --out <path>               Output JSON path`);
    return;
  }

  const report = await runFirstScreenAudit(args);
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
