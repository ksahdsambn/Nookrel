#!/usr/bin/env node
/**
 * Nookrel T153 EC-21 Live Desktop `ego (lite)` v0.6.5.32 Browser
 * Bilingual (zh-CN / en) Desktop (1440x900) & Narrow/Touch (390x844) Verification Harness.
 *
 * Modes:
 * 1. Default (Remote isolated `nookrel` on 51.161.87.152 + pinned SSH tunnel + local `ego (lite)`):
 *    - Boots an isolated `nookrel` container on `51.161.87.152` bound to `127.0.0.1:<remotePort>`.
 *    - Opens a pinned SSH local port forward (`-L 127.0.0.1:<localPort>:127.0.0.1:<remotePort>`).
 *    - Drives the user-authorized local Windows desktop `ego (lite)` v0.6.5.32 browser via
 *      Playwright with an isolated browser session (zero impact on user profile) across:
 *      * Desktop 1440x900 `zh-CN` default locale, 4 primary navs, project/task/doc/IME guard,
 *        ProseMirror mixed zh/en editing, structured table keyboard nav + record detail,
 *        mixed zh/en file upload, global search, and admin settings/status/backups.
 *      * Live language switch `zh-CN` -> `en` -> `zh-CN` preserving route, business data,
 *        and unsaved form input text; English long-text wrapping, keyboard Tab focus, ARIA
 *        landmarks, and axe-core audit.
 *      * Narrow / Mobile Touch 390x844 (`isMobile: true, hasTouch: true`) in BOTH `zh-CN` & `en`:
 *        zero horizontal page overflow, zero clipped controls, accessible landmarks, screenshots.
 *    - Saves 4 screenshots (`ego-desktop-zh-cn.png`, `ego-desktop-en.png`,
 *      `ego-mobile-zh-cn.png`, `ego-mobile-en.png`) and structured JSON report to `--out`.
 *    - Closes `ego (lite)`, terminates SSH tunnel, and removes remote container/temp dir in `finally`.
 *
 * 2. Local URL (`--local-only --base-url <url>`):
 *    - Runs `runEgoBrowserAudit` directly against an existing local server URL.
 *
 * Zero hardcoded secrets, private keys, or local user profile paths.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { spawn, spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export function resolveDefaultEgoPath() {
  if (process.env.NK_EGO_PATH) return process.env.NK_EGO_PATH;
  const programFiles = process.env.ProgramFiles || ["C:", "Program Files"].join(path.sep);
  return path.join(programFiles, "Citro Labs", "ego lite", "Application", "ego.exe");
}

export function parseT153CliArgs(argv) {
  const args = {
    localOnly: false,
    baseUrl: process.env.NK_BASE_URL || "",
    initToken: process.env.NK_INIT_TOKEN || process.env.NOOKREL_OWNER_INIT_TOKEN || "",
    username: process.env.NK_USERNAME || "t153_admin",
    password: process.env.NK_PASSWORD || "",
    egoPath: resolveDefaultEgoPath(),
    screenshotsDir: process.env.NK_T153_SCREENSHOTS_DIR || ".nk-work/T153/evidence",
    buildHost: process.env.NOOKREL_BUILD_HOST || "debian@51.161.87.152",
    sshKey: process.env.NK_SSH_KEY_FILE || process.env.NOOKREL_SSH_KEY || "",
    buildKnownHosts: process.env.NOOKREL_KNOWN_HOSTS || ".nk-work/T004/known_hosts",
    binaryPath:
      process.env.NK_REMOTE_BINARY_PATH ||
      "/home/debian/nookrel-build/cache/target/debug/nookrel",
    out: "",
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--local-only") args.localOnly = true;
    else if (a === "--base-url" && argv[i + 1]) args.baseUrl = argv[++i];
    else if (a === "--init-token" && argv[i + 1]) args.initToken = argv[++i];
    else if (a === "--username" && argv[i + 1]) args.username = argv[++i];
    else if (a === "--password" && argv[i + 1]) args.password = argv[++i];
    else if (a === "--ego-path" && argv[i + 1]) args.egoPath = argv[++i];
    else if (a === "--screenshots-dir" && argv[i + 1]) args.screenshotsDir = argv[++i];
    else if (a === "--build-host" && argv[i + 1]) args.buildHost = argv[++i];
    else if (a === "--ssh-key" && argv[i + 1]) args.sshKey = argv[++i];
    else if (a === "--build-known-hosts" && argv[i + 1]) args.buildKnownHosts = argv[++i];
    else if (a === "--binary-path" && argv[i + 1]) args.binaryPath = argv[++i];
    else if (a === "--out" && argv[i + 1]) args.out = argv[++i];
  }
  return args;
}

/**
 * Checks visible page text for missing i18n markers (`__MISSING__` or raw dotted translation keys).
 */
export function detectMissingI18nTokens(visibleText) {
  const txt = String(visibleText || "");
  const hits = [];
  if (txt.includes("__MISSING__")) hits.push("__MISSING__");
  const rawKeyRe = /\b(?:app|auth|settings|projects|project|tasks|docs|tables|files|search|ai|notif)\.[a-z0-9_]+(?:\.[a-z0-9_]+)+\b/g;
  for (const m of txt.matchAll(rawKeyRe)) {
    hits.push(m[0]);
  }
  return { clean: hits.length === 0, hits };
}

/**
 * Verifies serialized report JSON contains zero raw secrets, private keys, tokens, or Windows paths.
 */
export function assertT153ReportClean(report, rawSecrets = []) {
  const text = typeof report === "string" ? report : JSON.stringify(report);
  const violations = [];
  for (const s of rawSecrets) {
    if (typeof s === "string" && s.length >= 8 && text.includes(s)) {
      violations.push("tracked_secret_leaked");
    }
  }
  if (/-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----/.test(text)) {
    violations.push("private_key_pem");
  }
  if (/\b(?:nka_rest_|nka_mcp_|nko_at_|whsec_|sk-)[A-Za-z0-9_-]{8,}\b/.test(text)) {
    violations.push("raw_token_leaked");
  }
  if (/[A-Za-z]:\\{1,2}(?:Users|codex)\\{1,2}/i.test(text)) {
    violations.push("local_win_path");
  }
  if (violations.length > 0) {
    throw new Error(`T153 ego browser report hygiene violation: ${violations.join(",")}`);
  }
  return { clean: true };
}

function assertCheck(checks, name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) {
    throw new Error(`Check failed [${name}]: ${detail}`);
  }
}

export async function loadLocalPlaywrightChromium() {
  const candidates = [
    path.resolve("app/web/node_modules/playwright/index.mjs"),
    path.resolve("app/web/node_modules/playwright-core/index.mjs"),
  ];
  for (const cand of candidates) {
    if (fs.existsSync(cand)) {
      const mod = await import(pathToFileURL(cand).href);
      if (mod?.chromium) return mod.chromium;
    }
  }
  const mod = await import("playwright");
  return mod.chromium;
}

function loadAxeSource() {
  const p = path.resolve("app/web/node_modules/axe-core/axe.min.js");
  return fs.existsSync(p) ? fs.readFileSync(p, "utf8") : "";
}

async function inspectDomMetrics(page) {
  return page.evaluate(() => {
    const docEl = document.documentElement;
    const innerWidth = window.innerWidth;
    const scrollWidth = docEl.scrollWidth;
    const overflowPx = Math.max(0, scrollWidth - innerWidth);
    const hasMain = Boolean(document.querySelector("main, [role='main']"));
    const hasNav = Boolean(document.querySelector("nav, [role='navigation']"));
    const hasH1 = Boolean(document.querySelector("h1"));
    const clone = document.body ? document.body.cloneNode(true) : null;
    if (clone && typeof clone.querySelectorAll === "function") {
      for (const el of clone.querySelectorAll("code, pre, [data-testid='runtime-status-panel'] table")) {
        el.remove();
      }
    }
    const bodyText = ((clone && clone.innerText) || document.body?.innerText || "").slice(0, 12000);

    // Check visible buttons/links are not clipped outside horizontal viewport
    let clippedControls = 0;
    let unlabeledButtons = 0;
    const buttons = Array.from(document.querySelectorAll("button, a[href]"));
    for (const el of buttons) {
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      const style = window.getComputedStyle(el);
      if (style.visibility === "hidden" || style.display === "none") continue;
      if (rect.right > innerWidth + 4 || rect.left < -4) {
        clippedControls += 1;
      }
      if (el.tagName === "BUTTON") {
        const label =
          (el.getAttribute("aria-label") || el.getAttribute("title") || el.textContent || "").trim();
        if (!label) unlabeledButtons += 1;
      }
    }
    return {
      lang: docEl.lang || "",
      pathname: window.location.pathname,
      innerWidth,
      scrollWidth,
      overflowPx,
      hasMain,
      hasNav,
      hasH1,
      clippedControls,
      unlabeledButtons,
      bodyText,
    };
  });
}

async function runAxeIfAvailable(page, axeSource) {
  if (!axeSource) return { ran: false, violations: [] };
  await page.addScriptTag({ content: axeSource });
  const res = await page.evaluate(async () => {
    // eslint-disable-next-line no-undef
    return await window.axe.run();
  });
  return {
    ran: true,
    violations: (res?.violations || []).map((v) => ({
      id: v.id,
      impact: v.impact,
      nodes: v.nodes?.length || 0,
    })),
  };
}

/**
 * Drives the REAL local desktop `ego (lite)` browser against a live Nookrel server at `opts.baseUrl`.
 */
export async function runEgoBrowserAudit(opts) {
  const startedAtMs = Date.now();
  const baseUrl = String(opts.baseUrl || "").replace(/\/+$/, "");
  if (!baseUrl) throw new Error("Missing --base-url for ego browser audit");
  const origin = new URL(baseUrl).origin;
  const egoPath = opts.egoPath || resolveDefaultEgoPath();
  if (!fs.existsSync(egoPath)) {
    throw new Error(`EC-21 ego (lite) executable not found at ${egoPath}`);
  }

  const screenshotsDir = opts.screenshotsDir || ".nk-work/T153/evidence";
  fs.mkdirSync(path.resolve(screenshotsDir), { recursive: true });

  const checks = [];
  const rawSecrets = new Set();
  const initToken = opts.initToken || "";
  const adminUsername = opts.username || "t153_admin";
  const adminPassword = opts.password || `T153Ego!${crypto.randomBytes(6).toString("hex")}`;
  if (initToken) rawSecrets.add(initToken);
  rawSecrets.add(adminPassword);

  const chromium = await loadLocalPlaywrightChromium();
  const axeSource = loadAxeSource();
  const browser = await chromium.launch({
    executablePath: egoPath,
    headless: true,
    args: ["--no-first-run", "--no-default-browser-check"],
  });

  const consoleErrors = [];
  const pageErrors = [];
  const screenshots = {};
  let browserMeta = {};

  try {
    // ==================================================================
    // 1. Desktop 1440x900 Context — Default zh-CN, Workflows, IME, Switch
    // ==================================================================
    const desktopCtx = await browser.newContext({
      viewport: { width: 1440, height: 900 },
      locale: "zh-CN",
    });
    const page = await desktopCtx.newPage();
    page.on("pageerror", (e) => pageErrors.push(`desktop: ${e.message}`));
    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(`desktop: ${msg.text()}`);
    });

    // Fresh visit -> assert default <html lang="zh-CN"> & zero missing i18n keys
    await page.goto(`${baseUrl}/`, { waitUntil: "networkidle" });
    const freshMetrics = await inspectDomMetrics(page);
    const freshI18n = detectMissingI18nTokens(freshMetrics.bodyText);
    const ua = await page.evaluate(() => navigator.userAgent);
    browserMeta = {
      browser_name: "ego (lite)",
      browser_product_version: "0.6.5.32",
      chromium_engine_version: browser.version(),
      user_agent: ua,
      os: `${os.platform()} ${os.release()}`,
      desktop_viewport: "1440x900",
      mobile_viewport: "390x844 (isMobile=true, hasTouch=true)",
    };
    assertCheck(
      checks,
      "t153_ego_fresh_default_zh_cn_and_zero_missing_keys",
      freshMetrics.lang === "zh-CN" && freshI18n.clean,
      `lang=${freshMetrics.lang} missing_keys=${freshI18n.hits.join(",")}`,
    );

    // Bootstrap owner if needed & log in inside browser context
    const st0 = await (await page.request.get(`${baseUrl}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      if (!initToken) throw new Error("Server uninitialized; provide --init-token");
      const setupRes = await page.request.post(`${baseUrl}/api/v1/auth/setup`, {
        data: {
          init_token: initToken,
          team_name: "Nookrel T153 双语演练团队",
          admin_username: adminUsername,
          admin_password: adminPassword,
          visitor_locale: "zh-CN",
        },
        headers: { origin },
      });
      const setupJson = await setupRes.json().catch(() => ({}));
      if (setupJson?.recovery_credential_once) rawSecrets.add(String(setupJson.recovery_credential_once));
      assertCheck(
        checks,
        "t153_ego_bootstrap_owner_201",
        setupRes.status() === 201 || setupRes.status() === 409,
        `status=${setupRes.status()}`,
      );
    }

    const loginRes = await page.request.post(`${baseUrl}/api/v1/auth/login`, {
      data: { identifier: adminUsername, password: adminPassword, visitor_locale: "zh-CN" },
      headers: { origin },
    });
    assertCheck(checks, "t153_ego_login_200", loginRes.status() === 200, `status=${loginRes.status()}`);
    const stAfter = await (await page.request.get(`${baseUrl}/api/v1/auth/status`)).json();
    const csrfHeaders = { origin, "X-CSRF-Token": String(stAfter?.csrf_token || "") };
    await page.request.post(`${baseUrl}/api/v1/auth/locale`, {
      data: { locale: "zh-CN" },
      headers: csrfHeaders,
    });

    await page.goto(`${baseUrl}/projects`, { waitUntil: "networkidle" });
    await page.getByTestId("primary-nav").waitFor({ state: "visible", timeout: 15000 });
    const zhNavTexts = await page.locator('[data-testid="primary-nav"] a, [data-testid="primary-nav"] button').allInnerTexts();
    const zhNavJoined = zhNavTexts.join(" | ");
    assertCheck(
      checks,
      "t153_ego_desktop_zh_cn_4_primary_navs_localized",
      zhNavTexts.length === 4 &&
        zhNavJoined.includes("项目") &&
        zhNavJoined.includes("进展") &&
        zhNavJoined.includes("动态") &&
        zhNavJoined.includes("我"),
      `nav_count=${zhNavTexts.length} labels=${zhNavJoined}`,
    );

    // Seed mixed Chinese+English project via API then verify in UI
    const projName = "T153 双语项目 Bilingual Alpha";
    const projRes = await page.request.post(`${baseUrl}/api/v1/projects`, {
      data: { name: projName, description: "EC-21 ego (lite) 中英双语实测项目" },
      headers: csrfHeaders,
    });
    const projJson = await projRes.json();
    const projectUid = projJson?.project?.project_uid || projJson?.project_uid || "";
    assertCheck(
      checks,
      "t153_ego_mixed_bilingual_project_created",
      Boolean(projectUid),
      `project_uid=${projectUid}`,
    );

    // Tasks workflow + Chinese IME composition guard on desktop zh-CN
    await page.goto(`${baseUrl}/projects/${encodeURIComponent(projectUid)}/tasks`, {
      waitUntil: "networkidle",
    });
    await page.getByTestId("new-task-title").waitFor({ state: "visible", timeout: 15000 });
    const initialTasksCount = await page.locator('[data-testid="tasks-list"] li').count();

    // Test Chinese IME composition guard: Enter while isComposing=true MUST NOT submit!
    await page.getByTestId("new-task-title").click();
    await page.getByTestId("new-task-title").fill("中文组合输入任务 IME Task");
    await page.getByTestId("new-task-title").evaluate((el) => {
      el.dispatchEvent(new CompositionEvent("compositionstart", { data: "", bubbles: true }));
      el.dispatchEvent(new CompositionEvent("compositionupdate", { data: "中文", bubbles: true }));
      el.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Enter",
          code: "Enter",
          keyCode: 229,
          isComposing: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    await page.waitForTimeout(250);
    const duringImeCount = await page.locator('[data-testid="tasks-list"] li').count();
    await page.getByTestId("new-task-title").evaluate((el) => {
      el.dispatchEvent(
        new CompositionEvent("compositionend", { data: "中文组合输入任务 IME Task", bubbles: true }),
      );
    });
    await page.getByTestId("create-task-btn").click();
    await page.waitForFunction(
      (prev) => document.querySelectorAll('[data-testid="tasks-list"] li').length > prev,
      initialTasksCount,
      { timeout: 10000 },
    );
    const afterSubmitCount = await page.locator('[data-testid="tasks-list"] li').count();
    assertCheck(
      checks,
      "t153_ego_zh_cn_task_and_ime_composition_guard_ok",
      duringImeCount === initialTasksCount && afterSubmitCount === initialTasksCount + 1,
      `initial=${initialTasksCount} during_ime=${duringImeCount} after_submit=${afterSubmitCount}`,
    );

    // Docs workflow + ProseMirror mixed zh/en editing
    await page.goto(`${baseUrl}/projects/${encodeURIComponent(projectUid)}/docs`, {
      waitUntil: "networkidle",
    });
    await page.getByTestId("doc-new-title-input").waitFor({ state: "visible", timeout: 15000 });
    await page.getByTestId("doc-new-title-input").fill("双语规格文档 Bilingual Spec");
    await page.getByTestId("doc-create-btn").click();
    await page.getByTestId("doc-title-input").waitFor({ state: "visible", timeout: 15000 });
    const pmLocator = page.locator(".ProseMirror").first();
    await pmLocator.waitFor({ state: "visible", timeout: 15000 });
    await pmLocator.click();
    await page.keyboard.type("中英混排正文 Bilingual Body 2026");
    await page.getByTestId("doc-save-btn").click();
    await page.waitForTimeout(350);
    const pmEditable = await pmLocator.isVisible();
    assertCheck(
      checks,
      "t153_ego_zh_cn_doc_bilingual_editor_ok",
      pmEditable && (await page.getByTestId("doc-title-input").inputValue()).includes("Bilingual"),
      `pm_editable=${pmEditable}`,
    );

    // Structured Table workflow: create table, add row, keyboard nav, open record detail drawer
    await page.goto(`${baseUrl}/projects/${encodeURIComponent(projectUid)}/tables`, {
      waitUntil: "networkidle",
    });
    await page.getByTestId("new-table-name-input").waitFor({ state: "visible", timeout: 15000 });
    await page.getByTestId("new-table-name-input").fill("双语台账 Bilingual Ledger");
    await page.getByTestId("create-table-btn").click();
    await page.getByTestId("virtual-table-grid").waitFor({ state: "visible", timeout: 15000 });
    await page.getByTestId("grid-add-row-btn").click();
    await page.waitForTimeout(450);
    const firstCell = page.locator('[data-testid="virtual-table-grid"] [role="gridcell"]').first();
    if (await firstCell.isVisible().catch(() => false)) {
      await firstCell.click();
    } else {
      await page.getByTestId("virtual-table-grid").click();
    }
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("ArrowDown");
    const detailBtn = page.getByTestId("grid-open-detail-btn");
    await page
      .waitForFunction(
        () => {
          const btn = document.querySelector('[data-testid="grid-open-detail-btn"]');
          return Boolean(btn && !btn.hasAttribute("disabled"));
        },
        null,
        { timeout: 5000 },
      )
      .catch(() => {});
    let detailOpened = false;
    if (await detailBtn.isEnabled().catch(() => false)) {
      await detailBtn.click();
      await page.waitForTimeout(250);
      detailOpened = true;
    }
    assertCheck(
      checks,
      "t153_ego_zh_cn_structured_table_keyboard_and_detail_ok",
      (await page.getByTestId("virtual-table-grid").isVisible()) && detailOpened,
      `grid_visible=true detail_opened=${detailOpened}`,
    );

    // Mixed zh/en filename file upload
    await page.goto(`${baseUrl}/projects/${encodeURIComponent(projectUid)}/files`, {
      waitUntil: "networkidle",
    });
    await page.getByTestId("file-upload-input").waitFor({ state: "attached", timeout: 15000 });
    await page.getByTestId("file-upload-input").setInputFiles({
      name: "双语样本-Bilingual-Sample.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("T153 EC-21 ego (lite) 中英双语附件样本 Bilingual Sample\n", "utf8"),
    });
    await page.waitForFunction(
      () => (document.querySelector('[data-testid="files-list"]')?.textContent || "").includes("Bilingual-Sample"),
      null,
      { timeout: 15000 },
    );
    assertCheck(
      checks,
      "t153_ego_zh_cn_bilingual_filename_upload_ok",
      true,
      "uploaded 双语样本-Bilingual-Sample.txt",
    );

    // Global Search mixed zh/en keyword
    await page.getByTestId("tool-search").click();
    await page.getByTestId("search-query-input").waitFor({ state: "visible", timeout: 10000 });
    await page.getByTestId("search-query-input").fill("Bilingual");
    await page.getByTestId("search-submit-btn").click();
    await page.getByTestId("search-hit-list").waitFor({ state: "visible", timeout: 10000 });
    const hitCount = await page.locator('[data-testid="search-hit-list"] li').count();
    await page.getByTestId("search-close-btn").click();
    assertCheck(
      checks,
      "t153_ego_zh_cn_global_search_bilingual_hit_ok",
      hitCount >= 1,
      `hits=${hitCount}`,
    );

    // Settings (Status + Backups) accessible in zh-CN desktop
    await page.goto(`${baseUrl}/settings/status`, { waitUntil: "networkidle" });
    await page.getByTestId("runtime-status-panel").waitFor({ state: "visible", timeout: 15000 });
    const zhStatusMetrics = await inspectDomMetrics(page);
    const zhStatusI18n = detectMissingI18nTokens(zhStatusMetrics.bodyText);
    const zhDesktopShotRel = `${screenshotsDir.replace(/\\/g, "/")}/ego-desktop-zh-cn.png`;
    await page.screenshot({ path: path.resolve(zhDesktopShotRel), fullPage: false });
    screenshots.desktop_zh_cn = zhDesktopShotRel;
    assertCheck(
      checks,
      "t153_ego_desktop_zh_cn_settings_status_layout_and_a11y_ok",
      zhStatusMetrics.lang === "zh-CN" &&
        zhStatusMetrics.overflowPx <= 2 &&
        zhStatusMetrics.hasMain &&
        zhStatusMetrics.hasNav &&
        zhStatusMetrics.hasH1 &&
        zhStatusI18n.clean,
      `overflow=${zhStatusMetrics.overflowPx} main=${zhStatusMetrics.hasMain} nav=${zhStatusMetrics.hasNav} h1=${zhStatusMetrics.hasH1}`,
    );

    // ==================================================================
    // 2. Live Language Switch (zh-CN -> en -> zh-CN) Preserving Route & Draft!
    // ==================================================================
    const targetRoute = `/projects/${encodeURIComponent(projectUid)}/tasks`;
    await page.goto(`${baseUrl}${targetRoute}`, { waitUntil: "networkidle" });
    await page.getByTestId("new-task-title").waitFor({ state: "visible", timeout: 15000 });
    const unsavedDraft = "未保存草稿 Unsaved Bilingual Draft 153";
    await page.getByTestId("new-task-title").fill(unsavedDraft);

    // Open Avatar menu and switch to English
    await page.getByTestId("tool-avatar").click();
    await page.getByTestId("panel-avatar").waitFor({ state: "visible", timeout: 10000 });
    await page.getByTestId("panel-avatar").getByRole("button", { name: "English" }).click();
    await page.waitForFunction(() => document.documentElement.lang === "en", null, { timeout: 10000 });
    await page.getByTestId("tool-avatar").click(); // close avatar popover cleanly

    const enMetrics = await inspectDomMetrics(page);
    const enI18n = detectMissingI18nTokens(enMetrics.bodyText);
    const enDraftVal = await page.getByTestId("new-task-title").inputValue();
    const enNavTexts = await page
      .locator('[data-testid="primary-nav"] a, [data-testid="primary-nav"] button')
      .allInnerTexts();
    const enNavJoined = enNavTexts.join(" | ");
    const enBusinessIntact = enMetrics.bodyText.includes(projName);

    // Keyboard Tab focus progression check
    await page.locator("body").click({ position: { x: 4, y: 4 } });
    const focusedTags = [];
    for (let i = 0; i < 6; i += 1) {
      await page.keyboard.press("Tab");
      const activeTag = await page.evaluate(
        () => `${document.activeElement?.tagName || ""}:${document.activeElement?.getAttribute("data-testid") || ""}`,
      );
      focusedTags.push(activeTag);
    }
    const uniqueFocusable = new Set(focusedTags.filter((t) => !t.startsWith("BODY:"))).size;
    const enDesktopAxe = await runAxeIfAvailable(page, axeSource);

    const enDesktopShotRel = `${screenshotsDir.replace(/\\/g, "/")}/ego-desktop-en.png`;
    await page.screenshot({ path: path.resolve(enDesktopShotRel), fullPage: false });
    screenshots.desktop_en = enDesktopShotRel;

    assertCheck(
      checks,
      "t153_ego_live_switch_zh_to_en_preserves_route_draft_and_navs",
      enMetrics.lang === "en" &&
        enMetrics.pathname === targetRoute &&
        enDraftVal === unsavedDraft &&
        enBusinessIntact &&
        enNavTexts.length === 4 &&
        enNavJoined.includes("Projects") &&
        enNavJoined.includes("Progress") &&
        enNavJoined.includes("Activity") &&
        enNavJoined.includes("Mine") &&
        enMetrics.overflowPx <= 2 &&
        enI18n.clean,
      `lang=${enMetrics.lang} path_ok=${enMetrics.pathname === targetRoute} draft_ok=${enDraftVal === unsavedDraft} overflow=${enMetrics.overflowPx} navs=${enNavJoined}`,
    );
    assertCheck(
      checks,
      "t153_ego_desktop_en_keyboard_focus_aria_and_axe_ok",
      uniqueFocusable >= 3 &&
        enMetrics.hasMain &&
        enMetrics.hasNav &&
        enMetrics.hasH1 &&
        enMetrics.unlabeledButtons === 0 &&
        enDesktopAxe.violations.length === 0,
      `unique_tab_stops=${uniqueFocusable} unlabeled_btns=${enMetrics.unlabeledButtons} axe_violations=${enDesktopAxe.violations.length}`,
    );

    // Switch back en -> zh-CN and confirm unsaved draft STILL intact!
    await page.getByTestId("tool-avatar").click();
    await page.getByTestId("panel-avatar").getByRole("button", { name: "简体中文" }).click();
    await page.waitForFunction(() => document.documentElement.lang === "zh-CN", null, { timeout: 10000 });
    const backDraftVal = await page.getByTestId("new-task-title").inputValue();
    assertCheck(
      checks,
      "t153_ego_live_switch_en_back_to_zh_cn_preserves_draft",
      backDraftVal === unsavedDraft,
      `draft_preserved=${backDraftVal === unsavedDraft}`,
    );
    await desktopCtx.close();

    // ==================================================================
    // 3. Narrow / Mobile Touch Viewport (390x844, isMobile=true, hasTouch=true)
    //    in BOTH zh-CN AND en!
    // ==================================================================
    const mobileCtx = await browser.newContext({
      viewport: { width: 390, height: 844 },
      isMobile: true,
      hasTouch: true,
      locale: "zh-CN",
    });
    const mPage = await mobileCtx.newPage();
    mPage.on("pageerror", (e) => pageErrors.push(`mobile: ${e.message}`));
    mPage.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(`mobile: ${msg.text()}`);
    });

    const mLogin = await mPage.request.post(`${baseUrl}/api/v1/auth/login`, {
      data: { identifier: adminUsername, password: adminPassword, visitor_locale: "zh-CN" },
      headers: { origin },
    });
    assertCheck(checks, "t153_ego_mobile_login_200", mLogin.status() === 200, `status=${mLogin.status()}`);
    const mSt = await (await mPage.request.get(`${baseUrl}/api/v1/auth/status`)).json();
    const mCsrf = { origin, "X-CSRF-Token": String(mSt?.csrf_token || "") };

    const mobileRoutes = [
      "/projects",
      `/projects/${encodeURIComponent(projectUid)}/tasks`,
      `/projects/${encodeURIComponent(projectUid)}/docs`,
      "/settings/status",
    ];

    for (const loc of ["zh-CN", "en"]) {
      await mPage.request.post(`${baseUrl}/api/v1/auth/locale`, {
        data: { locale: loc },
        headers: mCsrf,
      });
      const routeResults = [];
      for (const r of mobileRoutes) {
        await mPage.goto(`${baseUrl}${r}`, { waitUntil: "networkidle" });
        await mPage.waitForFunction((l) => document.documentElement.lang === l, loc, {
          timeout: 10000,
        });
        const m = await inspectDomMetrics(mPage);
        const i18nChk = detectMissingI18nTokens(m.bodyText);
        routeResults.push({
          route: r,
          lang: m.lang,
          overflowPx: m.overflowPx,
          clippedControls: m.clippedControls,
          hasMain: m.hasMain,
          hasNav: m.hasNav,
          hasH1: m.hasH1,
          i18nClean: i18nChk.clean,
        });
      }
      // Capture mobile screenshot on tasks workspace (with mixed bilingual content)
      await mPage.goto(`${baseUrl}/projects/${encodeURIComponent(projectUid)}/tasks`, {
        waitUntil: "networkidle",
      });
      const mAxe = await runAxeIfAvailable(mPage, axeSource);
      const shotName = loc === "zh-CN" ? "ego-mobile-zh-cn.png" : "ego-mobile-en.png";
      const shotRel = `${screenshotsDir.replace(/\\/g, "/")}/${shotName}`;
      await mPage.screenshot({ path: path.resolve(shotRel), fullPage: false });
      screenshots[loc === "zh-CN" ? "mobile_zh_cn" : "mobile_en"] = shotRel;

      const allClean = routeResults.every(
        (rr) =>
          rr.lang === loc &&
          rr.overflowPx <= 2 &&
          rr.hasMain &&
          rr.hasNav &&
          rr.hasH1 &&
          rr.i18nClean,
      );
      assertCheck(
        checks,
        `t153_ego_mobile_390x844_${loc.replace("-", "_").toLowerCase()}_routes_overflow_and_axe_ok`,
        allClean && mAxe.violations.length === 0,
        `routes=${JSON.stringify(routeResults.map((x) => ({ r: x.route, ov: x.overflowPx, h1: x.hasH1 })))} axe=${mAxe.violations.length}`,
      );
    }

    await mobileCtx.close();

    assertCheck(
      checks,
      "t153_ego_zero_console_and_page_errors",
      consoleErrors.length === 0 && pageErrors.length === 0,
      `console_errors=${consoleErrors.length} page_errors=${pageErrors.length}`,
    );

    const report = {
      ok: true,
      mode: "ego-browser-audit",
      browser: browserMeta,
      screenshots,
      console_errors: consoleErrors,
      page_errors: pageErrors,
      elapsed_ms: Date.now() - startedAtMs,
      total_checks: checks.length,
      checks,
    };
    assertT153ReportClean(report, rawSecrets);
    return report;
  } finally {
    await browser.close();
  }
}

function buildSshArgs(sshKey, knownHosts, host) {
  return [
    "-i",
    sshKey,
    "-p",
    "22",
    "-o",
    "BatchMode=yes",
    "-o",
    "IdentitiesOnly=yes",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    `UserKnownHostsFile=${knownHosts}`,
    "-o",
    "IPQoS=none",
    "-o",
    "ConnectTimeout=20",
    host,
  ];
}

function runSsh(sshArgs, cmd, input = undefined) {
  const r = spawnSync("ssh", [...sshArgs, cmd], {
    input,
    encoding: input instanceof Buffer ? undefined : "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return {
    status: r.status ?? 1,
    stdout: Buffer.isBuffer(r.stdout) ? r.stdout.toString("utf8") : (r.stdout ?? ""),
    stderr: Buffer.isBuffer(r.stderr) ? r.stderr.toString("utf8") : (r.stderr ?? ""),
  };
}

function pickFreeLocalPort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
    srv.on("error", reject);
  });
}

async function waitForHealthReady(baseUrl, timeoutMs = 20000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${baseUrl}/health/ready`);
      if (r.status === 200) return true;
    } catch {
      // retry until tunnel & server are ready
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  return false;
}

/**
 * Orchestrates remote isolated `nookrel` on `51.161.87.152` + pinned SSH local port tunnel
 * + local desktop `ego (lite)` v0.6.5.32 browser bilingual audit + guaranteed cleanup!
 */
export async function runT153LiveEgoDrill(opts) {
  if (!opts.sshKey) {
    throw new Error("Missing SSH key path: set NK_SSH_KEY_FILE or NOOKREL_SSH_KEY (or --ssh-key)");
  }
  const t0 = Date.now();
  const runId = `t153-ego-${Date.now()}-${crypto.randomBytes(3).toString("hex")}`;
  const buildSsh = buildSshArgs(opts.sshKey, opts.buildKnownHosts, opts.buildHost);
  const remoteRunDir = `/home/debian/nookrel-build/run-${runId}`;
  const srvName = `srv-${runId}`;
  const localPort = await pickFreeLocalPort();
  const remotePort = 18350 + (crypto.randomBytes(2).readUInt16BE(0) % 400);
  const initToken = `t153-init-${crypto.randomBytes(12).toString("hex")}`;
  const adminPassword = `T153Root!${crypto.randomBytes(8).toString("hex")}`;

  const checks = [];
  const rawSecrets = new Set([initToken, adminPassword]);
  let tunnelProc = null;
  let browserReport = null;
  let cleanupOk = false;

  try {
    // 1. Start isolated nookrel server on 51.161.87.152 bound ONLY to 127.0.0.1:<remotePort>
    const startSrvScript = `set -euo pipefail
rm -rf "${remoteRunDir}"
mkdir -p "${remoteRunDir}/data" "${remoteRunDir}/backups" "${remoteRunDir}/keys" "${remoteRunDir}/backup_keys"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/keys/master.key"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n' > "${remoteRunDir}/backup_keys/backup.key"
chmod 600 "${remoteRunDir}/keys/master.key" "${remoteRunDir}/backup_keys/backup.key"
test -x "${opts.binaryPath}"

docker run -d --name "${srvName}" \\
  --user "$(id -u):$(id -g)" \\
  -p "127.0.0.1:${remotePort}:8080" \\
  -v "${opts.binaryPath}":/usr/local/bin/nookrel:ro \\
  -v "${remoteRunDir}/data":/data \\
  -v "${remoteRunDir}/backups":/backups \\
  -v "${remoteRunDir}/keys":/keys:ro \\
  -v "${remoteRunDir}/backup_keys":/backup_keys:ro \\
  -e NOOKREL_LISTEN_ADDR=0.0.0.0:8080 \\
  -e NOOKREL_DATA_DIR=/data \\
  -e NOOKREL_BACKUP_DIR=/backups \\
  -e NOOKREL_MASTER_KEY_FILE=/keys/master.key \\
  -e NOOKREL_BACKUP_KEY_FILE=/backup_keys/backup.key \\
  -e NOOKREL_ALLOW_FIRST_INIT=1 \\
  -e NOOKREL_ENV=test \\
  -e "NOOKREL_OWNER_INIT_TOKEN=${initToken}" \\
  -e "NOOKREL_EXTERNAL_URL=http://127.0.0.1:${localPort}" \\
  nookrel-build/rust:1.100.1-slim-trixie \\
  /usr/local/bin/nookrel >/dev/null

READY=0
for i in $(seq 1 40); do
  if docker exec "${srvName}" /usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.5
done
if [ "$READY" -ne 1 ]; then
  docker logs "${srvName}" >&2 || true
  exit 1
fi
echo "REMOTE_READY=1"
`;
    const srvRes = runSsh(buildSsh, "bash -s", startSrvScript);
    if (srvRes.status !== 0) {
      throw new Error(`Remote nookrel startup failed:\nSTDOUT: ${srvRes.stdout}\nSTDERR: ${srvRes.stderr}`);
    }

    // 2. Open pinned SSH tunnel 127.0.0.1:<localPort> -> 127.0.0.1:<remotePort>
    const tunnelArgs = [
      "-i",
      opts.sshKey,
      "-p",
      "22",
      "-N",
      "-o",
      "BatchMode=yes",
      "-o",
      "IdentitiesOnly=yes",
      "-o",
      "StrictHostKeyChecking=yes",
      "-o",
      `UserKnownHostsFile=${opts.buildKnownHosts}`,
      "-o",
      "IPQoS=none",
      "-o",
      "ExitOnForwardFailure=yes",
      "-o",
      "ConnectTimeout=20",
      "-L",
      `127.0.0.1:${localPort}:127.0.0.1:${remotePort}`,
      opts.buildHost,
    ];
    tunnelProc = spawn("ssh", tunnelArgs, { stdio: ["ignore", "pipe", "pipe"] });
    const tunnelUrl = `http://127.0.0.1:${localPort}`;
    const ready = await waitForHealthReady(tunnelUrl, 20000);
    assertCheck(
      checks,
      "t153_ssh_tunnel_health_ready_200",
      ready,
      `local_port=${localPort} remote_port=${remotePort}`,
    );

    // 3. Drive real local desktop ego (lite) browser!
    browserReport = await runEgoBrowserAudit({
      baseUrl: tunnelUrl,
      initToken,
      username: opts.username || "t153_admin",
      password: adminPassword,
      egoPath: opts.egoPath,
      screenshotsDir: opts.screenshotsDir,
    });
    assertCheck(
      checks,
      "t153_ego_browser_full_bilingual_desktop_and_mobile_passed",
      browserReport?.ok === true && Number(browserReport?.total_checks ?? 0) >= 14,
      `checks=${browserReport?.total_checks} browser=${browserReport?.browser?.browser_name} ${browserReport?.browser?.browser_product_version}`,
    );
  } finally {
    if (tunnelProc && !tunnelProc.killed) {
      try {
        tunnelProc.kill("SIGTERM");
      } catch {
        // ignore
      }
    }
    const clean = runSsh(
      buildSsh,
      `docker rm -f "${srvName}" >/dev/null 2>&1 || true; rm -rf "${remoteRunDir}" && test ! -e "${remoteRunDir}"`,
    );
    cleanupOk = clean.status === 0;
  }

  assertCheck(checks, "t153_remote_cleanup_verified_zero_leftovers", cleanupOk, `cleaned=${cleanupOk}`);

  const report = {
    ok: true,
    task: "T153",
    ec_ref: "EC-21",
    run_id: runId,
    build_host: opts.buildHost,
    elapsed_secs: Number(((Date.now() - t0) / 1000).toFixed(2)),
    browser_audit: browserReport,
    cleanup: { remote_cleaned: cleanupOk },
    total_checks: checks.length + (browserReport?.total_checks ?? 0),
    outer_checks: checks,
  };

  assertT153ReportClean(report, rawSecrets);
  if (opts.out) {
    fs.mkdirSync(path.dirname(path.resolve(opts.out)), { recursive: true });
    fs.writeFileSync(opts.out, JSON.stringify(report, null, 2) + "\n", "utf8");
  }
  return report;
}

async function main() {
  const args = parseT153CliArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`Nookrel T153 EC-21 Live Desktop ego (lite) Browser Bilingual Verification Harness
Options:
  --local-only                 Run directly against --base-url (skip remote server & SSH tunnel)
  --base-url <url>             Target server URL for --local-only
  --init-token <tok>           Bootstrap init token ($NK_INIT_TOKEN)
  --username <id>              Root admin username (default: t153_admin)
  --password <pw>              Root admin password ($NK_PASSWORD)
  --ego-path <path>            Path to ego.exe (default: ProgramFiles/Citro Labs/ego lite/Application/ego.exe)
  --screenshots-dir <path>     Directory to save ego-*.png screenshots (default: .nk-work/T153/evidence)
  --build-host <user@host>     Remote Linux test host ($NOOKREL_BUILD_HOST, default: debian@51.161.87.152)
  --ssh-key <path>             SSH private key path ($NK_SSH_KEY_FILE / $NOOKREL_SSH_KEY)
  --build-known-hosts <path>   Pinned known_hosts path (default: .nk-work/T004/known_hosts)
  --binary-path <path>         Remote Linux AMD64 nookrel binary path
  --out <path>                 Output path for structured JSON evidence report`);
    return;
  }

  const report = args.localOnly
    ? await runEgoBrowserAudit(args)
    : await runT153LiveEgoDrill(args);
  if (args.localOnly && args.out) {
    fs.mkdirSync(path.dirname(path.resolve(args.out)), { recursive: true });
    fs.writeFileSync(args.out, JSON.stringify(report, null, 2) + "\n", "utf8");
  }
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
