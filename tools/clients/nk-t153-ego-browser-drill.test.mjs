import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  assertT153ReportClean,
  detectMissingI18nTokens,
  loadLocalPlaywrightChromium,
  parseT153CliArgs,
  resolveDefaultEgoPath,
  runEgoBrowserAudit,
} from "./nk-t153-ego-browser-drill.mjs";

const FETCH_BAD_PORTS = new Set([
  1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665,
  6666, 6667, 6668, 6669, 6697, 10080,
]);

async function listenSafe(server) {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const addr = server.address();
    if (!FETCH_BAD_PORTS.has(addr.port)) {
      return `http://127.0.0.1:${addr.port}`;
    }
    await new Promise((resolve) => server.close(resolve));
  }
  throw new Error("Could not bind fetch-safe ephemeral port");
}

function readBodyText(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

function sendJson(res, status, obj, extraHeaders = {}) {
  res.writeHead(status, {
    "Content-Type": "application/json",
    "Cache-Control": "private, no-store, max-age=0",
    ...extraHeaders,
  });
  res.end(JSON.stringify(obj));
}

/**
 * Lightweight mock Nookrel SPA + API server for testing `runEgoBrowserAudit` locally
 * with the REAL desktop `ego (lite)` browser!
 */
async function startMockT153AppServer() {
  const state = {
    initialized: false,
    locale: "zh-CN",
    projectName: "",
    projectUid: "prj_mock_153",
    tasks: [],
  };

  const spaHtml = `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Nookrel T153 Mock</title>
  <style>
    * { box-sizing: border-box; }
    body { margin: 0; font-family: sans-serif; background: #fff; color: #111; }
    header, main { padding: 8px; max-width: 100vw; }
    nav, .bar { display: flex; flex-wrap: wrap; gap: 6px; }
    button, input { padding: 6px 10px; max-width: 100%; }
  </style>
</head>
<body>
  <header>
    <nav aria-label="Primary navigation" data-testid="primary-nav">
      <a href="/projects" data-nav="projects">项目</a>
      <a href="/progress" data-nav="progress">进展</a>
      <a href="/activity" data-nav="activity">动态</a>
      <a href="/mine" data-nav="mine">我自己</a>
    </nav>
    <div class="bar" data-testid="utility-bar">
      <button type="button" data-testid="tool-search">搜索</button>
      <button type="button" data-testid="tool-avatar">头像</button>
    </div>
    <section data-testid="panel-avatar" hidden>
      <button type="button" id="btn-zh">简体中文</button>
      <button type="button" id="btn-en">English</button>
    </section>
    <section data-testid="panel-search" hidden>
      <input type="text" data-testid="search-query-input" aria-label="Search query" />
      <button type="button" data-testid="search-submit-btn">Go</button>
      <button type="button" data-testid="search-close-btn">Close</button>
      <ul data-testid="search-hit-list" hidden><li>Bilingual Hit</li></ul>
    </section>
  </header>
  <main>
    <h1 id="page-title">Nookrel</h1>
    <p id="proj-banner"></p>

    <section id="view-tasks" hidden>
      <form data-testid="create-task-form">
        <label for="new-task-title">Task</label>
        <input id="new-task-title" type="text" data-testid="new-task-title" />
        <button type="submit" data-testid="create-task-btn">Add Task</button>
      </form>
      <ul data-testid="tasks-list"></ul>
    </section>

    <section id="view-docs" hidden>
      <label for="doc-new-title">Doc</label>
      <input id="doc-new-title" type="text" data-testid="doc-new-title-input" />
      <button type="button" data-testid="doc-create-btn">Create Doc</button>
      <div id="doc-editor" hidden>
        <label for="doc-title-in">Doc Title</label>
        <input id="doc-title-in" type="text" data-testid="doc-title-input" />
        <div class="ProseMirror" contenteditable="true" aria-label="Document body"></div>
        <button type="button" data-testid="doc-save-btn">Save</button>
      </div>
    </section>

    <section id="view-tables" hidden>
      <label for="tbl-name">Table</label>
      <input id="tbl-name" type="text" data-testid="new-table-name-input" />
      <button type="button" data-testid="create-table-btn">Create Table</button>
      <div data-testid="virtual-table-grid" tabindex="0" hidden>
        <button type="button" data-testid="grid-add-row-btn">Add Row</button>
        <button type="button" data-testid="grid-open-detail-btn">Detail</button>
      </div>
    </section>

    <section id="view-files" hidden>
      <label for="file-up">Upload</label>
      <input id="file-up" type="file" data-testid="file-upload-input" />
      <ul data-testid="files-list"></ul>
    </section>

    <section id="view-status" data-testid="runtime-status-panel" hidden>
      <p>Runtime Status OK</p>
    </section>
  </main>
  <script>
    const DICT = {
      "zh-CN": { projects: "项目", progress: "进展", activity: "动态", mine: "我自己", search: "搜索", avatar: "头像" },
      "en": { projects: "Projects", progress: "Progress", activity: "Activity", mine: "Mine", search: "Search", avatar: "Avatar" },
    };
    function applyLocale(loc) {
      document.documentElement.lang = loc;
      const d = DICT[loc] || DICT["zh-CN"];
      document.querySelector('[data-nav="projects"]').textContent = d.projects;
      document.querySelector('[data-nav="progress"]').textContent = d.progress;
      document.querySelector('[data-nav="activity"]').textContent = d.activity;
      document.querySelector('[data-nav="mine"]').textContent = d.mine;
      document.querySelector('[data-testid="tool-search"]').textContent = d.search;
      document.querySelector('[data-testid="tool-avatar"]').textContent = d.avatar;
    }
    async function boot() {
      const st = await (await fetch("/api/v1/auth/status")).json();
      applyLocale(st.locale || "zh-CN");
      document.getElementById("proj-banner").textContent = st.project_name || "";
      const p = window.location.pathname;
      if (p.endsWith("/tasks")) document.getElementById("view-tasks").hidden = false;
      else if (p.endsWith("/docs")) document.getElementById("view-docs").hidden = false;
      else if (p.endsWith("/tables")) document.getElementById("view-tables").hidden = false;
      else if (p.endsWith("/files")) document.getElementById("view-files").hidden = false;
      else if (p.includes("/settings/status")) document.getElementById("view-status").hidden = false;
    }
    let composing = false;
    document.addEventListener("compositionstart", () => { composing = true; }, true);
    document.addEventListener("compositionend", () => { composing = false; }, true);
    document.addEventListener("keydown", (ev) => {
      if ((ev.isComposing || composing || ev.keyCode === 229) && ev.key === "Enter") {
        ev.preventDefault();
      }
    }, true);

    document.querySelector('[data-testid="tool-avatar"]').onclick = () => {
      const p = document.querySelector('[data-testid="panel-avatar"]');
      p.hidden = !p.hidden;
    };
    document.getElementById("btn-en").onclick = async () => {
      await fetch("/api/v1/auth/locale", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ locale: "en" }) });
      applyLocale("en");
    };
    document.getElementById("btn-zh").onclick = async () => {
      await fetch("/api/v1/auth/locale", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ locale: "zh-CN" }) });
      applyLocale("zh-CN");
    };
    document.querySelector('[data-testid="tool-search"]').onclick = () => {
      document.querySelector('[data-testid="panel-search"]').hidden = false;
    };
    document.querySelector('[data-testid="search-submit-btn"]').onclick = () => {
      document.querySelector('[data-testid="search-hit-list"]').hidden = false;
    };
    document.querySelector('[data-testid="search-close-btn"]').onclick = () => {
      document.querySelector('[data-testid="panel-search"]').hidden = true;
    };
    document.querySelector('[data-testid="create-task-form"]').onsubmit = (e) => {
      e.preventDefault();
      const inp = document.querySelector('[data-testid="new-task-title"]');
      const li = document.createElement("li");
      li.textContent = inp.value;
      document.querySelector('[data-testid="tasks-list"]').appendChild(li);
      inp.value = "";
    };
    document.querySelector('[data-testid="doc-create-btn"]').onclick = () => {
      const title = document.querySelector('[data-testid="doc-new-title-input"]').value;
      document.querySelector('[data-testid="doc-title-input"]').value = title;
      document.getElementById("doc-editor").hidden = false;
    };
    document.querySelector('[data-testid="create-table-btn"]').onclick = () => {
      document.querySelector('[data-testid="virtual-table-grid"]').hidden = false;
    };
    document.querySelector('[data-testid="file-upload-input"]').onchange = (e) => {
      const files = e.target.files || [];
      for (const f of files) {
        const li = document.createElement("li");
        li.textContent = f.name;
        document.querySelector('[data-testid="files-list"]').appendChild(li);
      }
    };
    boot();
  </script>
</body>
</html>`;

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    const pathname = url.pathname;
    const method = req.method || "GET";
    const body = await readBodyText(req);
    const parseJson = () => (body.trim() ? JSON.parse(body) : {});

    if (pathname === "/health/ready") return sendJson(res, 200, { status: "ready" });
    if (pathname === "/api/v1/auth/status") {
      return sendJson(res, 200, {
        initialized: state.initialized,
        csrf_token: "mock-csrf",
        locale: state.locale,
        project_name: state.projectName,
      });
    }
    if (method === "POST" && pathname === "/api/v1/auth/setup") {
      state.initialized = true;
      return sendJson(res, 201, { admin_user_uid: "usr_1", recovery_credential_once: "RECOV-MOCK-153" });
    }
    if (method === "POST" && pathname === "/api/v1/auth/login") {
      return sendJson(res, 200, { ok: true, csrf_token: "mock-csrf" });
    }
    if (method === "POST" && pathname === "/api/v1/auth/locale") {
      const b = parseJson();
      state.locale = b.locale || "zh-CN";
      return sendJson(res, 200, { ok: true, locale: state.locale });
    }
    if (method === "POST" && pathname === "/api/v1/projects") {
      const b = parseJson();
      state.projectName = b.name;
      return sendJson(res, 201, { project: { project_uid: state.projectUid, name: b.name } });
    }
    res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
    res.end(spaHtml);
  });

  const baseUrl = await listenSafe(server);
  return { baseUrl, close: () => new Promise((r) => server.close(r)) };
}

test("T153 CLI parser, ego path resolver, missing-i18n detector & report hygiene contract", () => {
  const cli = parseT153CliArgs([
    "--local-only",
    "--base-url",
    "http://127.0.0.1:18350",
    "--screenshots-dir",
    ".nk-work/T153/evidence",
    "--out",
    "ego.json",
  ]);
  assert.equal(cli.localOnly, true);
  assert.equal(cli.baseUrl, "http://127.0.0.1:18350");
  assert.equal(cli.out, "ego.json");
  assert.match(resolveDefaultEgoPath(), /ego\.exe$/i);

  assert.equal(detectMissingI18nTokens("项目 进展 动态 我自己 Projects Mine").clean, true);
  assert.equal(detectMissingI18nTokens("Oops __MISSING__ key").clean, false);
  assert.equal(detectMissingI18nTokens("Raw app.nav.projects leaked").clean, false);

  const syntheticPem = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");
  const syntheticWinPath = ["C:", "Users", "alice", "key.pem"].join("\\");
  assert.deepEqual(assertT153ReportClean({ ok: true, browser: "ego (lite)" }, ["PassSecret!1"]), {
    clean: true,
  });
  assert.throws(() => assertT153ReportClean({ s: "PassSecret!1" }, ["PassSecret!1"]), /tracked_secret/);
  assert.throws(() => assertT153ReportClean({ p: syntheticPem }), /private_key_pem/);
  assert.throws(() => assertT153ReportClean({ p: syntheticWinPath }), /local_win_path/);
});

test("T153 real local ego (lite) browser audit runs desktop (1440x900) + mobile (390x844) zh-CN/en & IME guard cleanly", async () => {
  const egoPath = resolveDefaultEgoPath();
  if (!fs.existsSync(egoPath)) {
    return;
  }
  const chromium = await loadLocalPlaywrightChromium();
  assert.ok(chromium);

  const mock = await startMockT153AppServer();
  const tmpShots = fs.mkdtempSync(path.join(os.tmpdir(), "nk-t153-shots-"));
  const relShots = path.relative(process.cwd(), tmpShots);
  const initToken = "t153-mock-init-token";
  const adminPw = "T153MockEgo!1234";

  try {
    const report = await runEgoBrowserAudit({
      baseUrl: mock.baseUrl,
      initToken,
      username: "t153_admin",
      password: adminPw,
      egoPath,
      screenshotsDir: tmpShots,
    });
    assert.equal(report.ok, true);
    assert.equal(report.browser.browser_name, "ego (lite)");
    assert.equal(report.console_errors.length, 0);
    assert.equal(report.page_errors.length, 0);
    assert.ok(report.total_checks >= 15);
    assert.ok(fs.existsSync(path.join(tmpShots, "ego-desktop-zh-cn.png")));
    assert.ok(fs.existsSync(path.join(tmpShots, "ego-desktop-en.png")));
    assert.ok(fs.existsSync(path.join(tmpShots, "ego-mobile-zh-cn.png")));
    assert.ok(fs.existsSync(path.join(tmpShots, "ego-mobile-en.png")));
    void relShots;
  } finally {
    await mock.close();
    fs.rmSync(tmpShots, { recursive: true, force: true });
  }
});
