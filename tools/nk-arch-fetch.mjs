#!/usr/bin/env node
// T003 取证：从公共注册表与官方资料读取候选包的版本、许可与文档，写成带抓取时间的快照；
// 再把快照里的版本与许可回填到依赖登记。只读取公开元数据，不发送任何业务内容，不使用凭据。
//
//   node tools/nk-arch-fetch.mjs fetch [--out <文件>]     任一包查询失败即非零退出且不写快照
//   node tools/nk-arch-fetch.mjs sync                     把快照的版本与许可回填到 dependencies.json
//   node tools/nk-arch-fetch.mjs compare --fresh <文件>    比较新快照与已登记快照的版本、许可差异
//
// 目的地：crates.io、registry.npmjs.org、static.rust-lang.org、sqlite.org、raw.githubusercontent.com、
// api.github.com，以及决策源里引用的官方文档地址。允许范围：只读公开元数据。失败处理：每项最多三次
// 有界重试，Node 内置请求失败时改用 curl；仍然失败则如实记录，包查询失败不写快照。
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { ARCH_DIR, SNAPSHOT_FILE, DECISION_FILES, loadDecisions, readJsonFile, prdFacts } from "./nk-arch-lib.mjs";
import { root, sha256, stamp, log } from "./nk-lib.mjs";

const rootDir = root();
const HERE = path.dirname(fileURLToPath(import.meta.url));
const UA = "Nookrel-dependency-audit/0.1 (architecture decision verification; contact via repository)";
const SCHEMA = "nookrel-registry-snapshot/1";
const MAX_ATTEMPTS = 3;
const CONCURRENCY = 6;
// WAL 修复检索窗口的下界：候选版本之前两代主版本内的全部发布日志。
const WAL_WINDOW_FROM = "3.45.0";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function parseArgs(rest) {
  const a = {};
  for (let i = 0; i < rest.length; i++) {
    if (!rest[i].startsWith("--")) continue;
    const k = rest[i].slice(2);
    const v = rest[i + 1];
    a[k] = v && !v.startsWith("--") ? (i++, v) : true;
  }
  return a;
}

// 单次读取：先内置请求，网络层失败再交给 curl。返回状态、字节与正文。
async function readUrl(url, accept, timeoutMs = 60000) {
  let fetchError = null;
  try {
    const r = await fetch(url, { headers: { "user-agent": UA, accept: accept ?? "*/*" }, redirect: "follow", signal: AbortSignal.timeout(timeoutMs) });
    const buf = Buffer.from(await r.arrayBuffer());
    return { status: r.status, buf, via: "fetch" };
  } catch (e) {
    fetchError = String(e).slice(0, 80);
  }
  // 内置请求的网络层失败：改用 curl 重读，正文落临时文件，状态码取 curl 的真实结果。
  const tmp = path.join(os.tmpdir(), `nookrel-fetch-${process.pid}-${crypto.randomBytes(6).toString("hex")}`);
  const c = spawnSync("curl", ["-sS", "-L", "-m", String(Math.round(timeoutMs / 1000)), "-A", UA, ...(accept ? ["-H", `Accept: ${accept}`] : []), "-o", tmp, "-w", "%{http_code}", url], { encoding: "utf8" });
  let buf = Buffer.alloc(0);
  if (fs.existsSync(tmp)) {
    buf = fs.readFileSync(tmp);
    fs.rmSync(tmp, { force: true });
  }
  const status = c.status === 0 ? Number(c.stdout.trim()) : 0;
  if (status >= 200) return { status, buf, via: "curl", fetchError };
  return { status, buf, via: "curl", fetchError, error: (c.stderr || "").trim().slice(0, 120) || `HTTP ${status}` };
}

// 有界重试：网络错误或 5xx/429 重试，4xx 不重试。
async function obtain(url, accept, timeoutMs = 60000) {
  let last;
  for (let i = 1; i <= MAX_ATTEMPTS; i++) {
    try {
      last = await readUrl(url, accept, timeoutMs);
      if (last.status >= 200 && last.status < 500) return { ...last, attempts: i };
      last.error = `HTTP ${last.status}`;
    } catch (e) {
      last = { status: 0, buf: Buffer.alloc(0), error: String(e).slice(0, 120) };
    }
    if (i < MAX_ATTEMPTS) await sleep(1000 * i);
  }
  return { ...last, attempts: MAX_ATTEMPTS };
}

// 固定并发地跑一组异步任务。
async function pool(items, worker) {
  const results = new Array(items.length);
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(CONCURRENCY, items.length) }, async () => {
      while (next < items.length) {
        const i = next++;
        results[i] = await worker(items[i], i);
      }
    }),
  );
  return results;
}

async function queryPackage(p) {
  if (p.registry === "crates") {
    const r = await obtain(`https://crates.io/api/v1/crates/${p.name}`);
    if (r.status !== 200) return { ...p, ok: false, status: r.status, error: r.error ?? "查询失败", attempts: r.attempts };
    let j;
    try {
      j = JSON.parse(r.buf.toString("utf8"));
    } catch {
      return { ...p, ok: false, status: r.status, error: "响应无法解析", attempts: r.attempts };
    }
    const latest = j.crate?.max_stable_version;
    const v = (j.versions ?? []).find((x) => x.num === latest);
    if (!latest || !v) return { ...p, ok: false, status: r.status, error: "缺少稳定版本记录", attempts: r.attempts };
    return {
      ...p,
      ok: true,
      status: r.status,
      attempts: r.attempts,
      latest,
      license: normalizeLicense(v.license),
      msrv: v.rust_version ?? null,
      repository: j.crate.repository ?? null,
      published_at: String(v.created_at ?? "").slice(0, 10),
      yanked: !!v.yanked,
      // 特性表保留完整展开（特性名到启用项），默认特性的展开另列一项，供核对最小启用清单。
      features: v.features ?? {},
      default_features: v.features?.default ?? [],
    };
  }
  const abbr = await obtain(`https://registry.npmjs.org/${encodeURIComponent(p.name)}`, "application/vnd.npm.install-v1+json");
  const last = await obtain(`https://registry.npmjs.org/${encodeURIComponent(p.name)}/latest`);
  if (abbr.status !== 200 || last.status !== 200) return { ...p, ok: false, status: [abbr.status, last.status], error: abbr.error ?? last.error ?? "查询失败", attempts: [abbr.attempts, last.attempts] };
  try {
    const a = JSON.parse(abbr.buf.toString("utf8"));
    const m = JSON.parse(last.buf.toString("utf8"));
    const repo = m.repository && (typeof m.repository === "string" ? m.repository : m.repository.url);
    return {
      ...p,
      ok: true,
      status: 200,
      attempts: [abbr.attempts, last.attempts],
      latest: m.version,
      license: normalizeLicense(m.license),
      msrv: null,
      repository: repo ? String(repo).replace(/^git\+/, "").replace(/\.git$/, "") : null,
      // 简略元数据只有整份文档的最近修改时间，没有各版本的发布时间，也看不出版本是否已撤回：如实留空。
      published_at: null,
      registry_modified_at: a.modified ? String(a.modified).slice(0, 10) : null,
      yanked: null,
      // npm 包没有 Cargo 意义上的特性。
      features: {},
      default_features: [],
    };
  } catch (e) {
    return { ...p, ok: false, status: 200, error: `响应无法解析：${String(e.message).slice(0, 60)}` };
  }
}

// 注册表许可写法不一：斜杠表示“或”，对象取类型；统一成 SPDX 表达式文本。
function normalizeLicense(license) {
  if (!license) return null;
  if (typeof license === "object") return license.type ?? null;
  const text = String(license).trim();
  if (/^SEE LICENSE IN/i.test(text) || /^LicenseRef/i.test(text)) return text;
  return text
    .replace(/\s*\/\s*/g, " OR ")
    .replace(/\s+/g, " ")
    .trim();
}

const textOf = (buf) => buf.toString("utf8");
// 清单文件某个一级小节的正文，以及 [features] 小节里的特性名。
const tomlSection = (text, name) => new RegExp(`^\\[${name}\\]\\r?\\n([\\s\\S]*?)(?=^\\[|(?![\\s\\S]))`, "m").exec(text)?.[1] ?? "";
const featureNames = (section) =>
  [...section.matchAll(/^([A-Za-z0-9_-]+)\s*=\s*(?:\[|[A-Za-z0-9_"])/gm)]
    .map((m) => m[1])
    .sort();
// 分发与构建相关的 Linux 目标：两种架构各有全静态与动态链接两种。
// 清单按表头切成序列：单层表头是包或目标自身的表，双层表头是其组件、扩展名等子表。
const tomlTables = (text) => {
  const heads = [...text.matchAll(/^\[{1,2}[^\]\n]+\]{1,2}\r?$/gm)];
  return heads.map((h, i) => ({ head: h[0].trim(), body: text.slice(h.index + h[0].length, heads[i + 1]?.index ?? text.length) }));
};
const LINUX_TARGETS = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"];
const stripTags = (html) => textOf(html).replace(/<script[\s\S]*?<\/script>/gi, " ").replace(/<style[\s\S]*?<\/style>/gi, " ").replace(/<[^>]+>/g, " ").replace(/&nbsp;|&#160;/g, " ").replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/\s+/g, " ");

const versionTuple = (v) => v.split(".").map(Number);
// “3.45.0”不低于“3.44.2”这类三段版本号比较；两段写法按缺省的第三段为 0 处理。
const atLeast = (a, b) => {
  const x = versionTuple(a);
  const y = versionTuple(b);
  for (let i = 0; i < 3; i++) {
    if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  }
  return true;
};

// 许可正文识别：从正文标题句认出 SIL 开放字体许可 1.1、Apache 2.0 与 GNU AGPL 第 3 版，只记识别结果。
const detectLicense = (buf) => {
  const t = stripTags(buf);
  return {
    "OFL-1.1": /SIL OPEN FONT LICENSE Version 1\.1/.test(t),
    "Apache-2.0": /Apache License\s+Version 2\.0, January 2004/.test(t),
    "AGPL-3.0-only": /GNU AFFERO GENERAL PUBLIC LICENSE\s+Version 3, 19 November 2007/.test(t),
  };
};

// 决策源里引用的全部地址（basis、sources、source、url 键下的 https 地址）。
function collectUrls(value, out) {
  if (Array.isArray(value)) {
    for (const v of value) collectUrls(v, out);
  } else if (value && typeof value === "object") {
    for (const [k, v] of Object.entries(value)) {
      if (k === "url" && typeof v === "string" && /^https:\/\//.test(v)) out.add(v);
      else collectUrls(v, out);
    }
  }
}

async function doFetch(args) {
  const d = loadDecisions(rootDir);
  const deps = d.dependencies ?? [];
  const packages = [];
  const seen = new Set();
  for (const e of deps) {
    if (!e.registry || !e.name) continue;
    const key = `${e.registry}:${e.name}`;
    if (seen.has(key)) continue;
    seen.add(key);
    packages.push({ registry: e.registry, name: e.name });
  }
  if (!packages.length) {
    log({ ok: false, code: "NO_PACKAGES" });
    return 2;
  }
  const startedAt = new Date();
  const pkgResults = await pool(packages, queryPackage);
  const failed = pkgResults.filter((p) => !p.ok);
  if (failed.length) {
    log({ ok: false, code: "PACKAGE_QUERY_FAILED", failed: failed.map((p) => `${p.registry}:${p.name} ${p.error}`), snapshot_written: false });
    return 3;
  }

  const facts = { sqlite: {}, rmcp: {}, rust: {}, github: {}, license_texts: {}, npm_latest: {} };
  const cited = new Set();
  for (const name of DECISION_FILES) if (d[name.replace(".json", "")]) collectUrls(d[name.replace(".json", "")], cited);

  const sources = [];
  const recordSource = (url, r, extra = {}) => {
    if (r.status === 200 && r.buf.length) {
      const detected = detectLicense(r.buf);
      if (Object.values(detected).some(Boolean)) facts.license_texts[url] = detected;
    }
    sources.push({ url, ok: r.status === 200, status: r.status, bytes: r.buf.length, sha256: r.buf.length ? sha256(r.buf) : null, via: r.via, attempts: r.attempts, error: r.status === 200 ? null : r.error ?? null, ...extra });
    return r;
  };

  // 事实一：Rust 稳定工具链清单。
  const channelUrl = "https://static.rust-lang.org/dist/channel-rust-stable.toml";
  const ch = recordSource(channelUrl, await obtain(channelUrl), { fact: "rust-channel" });
  if (ch.status === 200) {
    // 稳定通道清单里 clippy、rustfmt 的包名带 -preview 后缀；版本号取各包自己的 version 字段。
    const t = textOf(ch.buf);
    const ver = (pkg) => new RegExp(`^\\[pkg\\.${pkg}\\]\\r?\\nversion = "([^"]+)"`, "m").exec(t)?.[1] ?? null;
    // 目标的工具链清单由自身表与 components、extensions 两张子表组成，须连同子表一起读。
    const tables = tomlTables(t);
    const block = (name) => tables.filter((x) => x.head === `[${name}]` || x.head.startsWith(`[[${name}.`)).map((x) => x.body).join("\n");
    const targets = {};
    for (const triple of LINUX_TARGETS) {
      const rust = block(`pkg.rust.target.${triple}`);
      const std = block(`pkg.rust-std.target.${triple}`);
      targets[triple] = {
        toolchain: /^available = true$/m.test(rust),
        std: /^available = true$/m.test(std),
        clippy: /^pkg = "clippy-preview"$/m.test(rust),
        rustfmt: /^pkg = "rustfmt-preview"$/m.test(rust),
      };
    }
    facts.rust = {
      manifest_date: /^date = "([^"]+)"/m.exec(t)?.[1] ?? null,
      rustc: ver("rustc"),
      cargo: ver("cargo"),
      clippy: ver("clippy-preview"),
      rustfmt: ver("rustfmt-preview"),
      targets,
      wasm32_unknown_unknown_std: /^available = true$/m.test(block("pkg.rust-std.target.wasm32-unknown-unknown")),
    };
  }

  // 事实二：rusqlite 发布标签内的 SQLite 版本、编译选项与特性。
  const rus = pkgResults.find((p) => p.registry === "crates" && p.name === "rusqlite");
  if (rus?.ok) {
    facts.sqlite.rusqlite_version = rus.latest;
    const base = `https://raw.githubusercontent.com/rusqlite/rusqlite/v${rus.latest}`;
    const h = recordSource(`${base}/libsqlite3-sys/sqlite3/sqlite3.h`, await obtain(`${base}/libsqlite3-sys/sqlite3/sqlite3.h`), { fact: "sqlite-header" });
    if (h.status === 200) {
      const t = textOf(h.buf);
      facts.sqlite.version = /#define SQLITE_VERSION\s+"([^"]+)"/.exec(t)?.[1] ?? null;
      facts.sqlite.source_id = /#define SQLITE_SOURCE_ID\s+"([^"]+)"/.exec(t)?.[1] ?? null;
    }
    const b = recordSource(`${base}/libsqlite3-sys/build.rs`, await obtain(`${base}/libsqlite3-sys/build.rs`), { fact: "sqlite-build-flags" });
    if (b.status === 200) facts.sqlite.compile_flags = [...new Set([...textOf(b.buf).matchAll(/-D(SQLITE_[A-Z0-9_]+)/g)].map((m) => m[1]))].sort();
    const c = recordSource(`${base}/Cargo.toml`, await obtain(`${base}/Cargo.toml`), { fact: "rusqlite-features" });
    if (c.status === 200) facts.sqlite.rusqlite_features = featureNames(tomlSection(textOf(c.buf), "features"));
  }

  // 事实三：SQLite 发布日志窗口内提到 WAL 的句子。
  const chronUrl = "https://www.sqlite.org/chronology.html";
  const chron = recordSource(chronUrl, await obtain(chronUrl), { fact: "sqlite-chronology" });
  if (chron.status === 200 && facts.sqlite.version) {
    // 发布日志地址形如 releaselog/3_55_0.html，对应版本 3.55.0。
    const versions = [...new Set([...textOf(chron.buf).matchAll(/releaselog\/3_(\d+)_(\d+)\.html/g)].map((m) => `3.${m[1]}.${m[2]}`))].filter((v) => atLeast(v, WAL_WINDOW_FROM) && atLeast(facts.sqlite.version, v));
    versions.sort((a, b) => (atLeast(a, b) ? 1 : -1));
    facts.sqlite.window = { from: WAL_WINDOW_FROM, to: facts.sqlite.version, releases: versions.length };
    const logs = [];
    for (const v of versions) {
      const url = `https://www.sqlite.org/releaselog/${v.replace(/\./g, "_")}.html`;
      const r = recordSource(url, await obtain(url), { fact: "sqlite-releaselog", version: v });
      if (r.status === 200) {
        const text = stripTags(r.buf);
        const hits = text.split(/(?<=[.!?])\s+/).filter((s) => /\bWAL\b/.test(s)).map((s) => s.trim());
        if (hits.length) logs.push({ version: v, mentions: hits });
      }
      await sleep(150);
    }
    facts.sqlite.wal_mentions = logs;
  }

  // 事实三之二：WAL 文档中“The WAL-Reset Bug”一节的全部句子（具名修复的依据）。
  // 影响范围、修复版本与回移版本的那几句不含缺陷名，须取整节而不是只取含缺陷名的句子。
  const walDocUrl = "https://www.sqlite.org/wal.html";
  const walDoc = recordSource(walDocUrl, await obtain(walDocUrl), { fact: "sqlite-wal-doc" });
  if (walDoc.status === 200) {
    const html = textOf(walDoc.buf);
    const heads = [...html.matchAll(/<h1\b[^>]*>[\s\S]*?<\/h1>/g)];
    const sections = heads.map((h, i) => ({ head: stripTags(h[0]), body: html.slice(h.index, heads[i + 1]?.index ?? html.length) }));
    const section = sections.find((s) => /WAL-Reset Bug/i.test(s.head));
    // 找不到该节时留空，由 sync 报“未解析出修复版本”，不静默通过。
    facts.sqlite.wal_doc = { url: walDocUrl, heading: section?.head ?? null, sentences: section ? stripTags(section.body).split(/(?<=[.!?])\s+/).map((s) => s.trim()).filter(Boolean) : [] };
  }

  // 事实四：MCP Rust SDK 发布标签内的协议版本与特性。
  const mcpSrc = d.mcp?.sources ?? [];
  const modelUrl = mcpSrc.map((s) => s?.url).find((u) => /rust-sdk\/[^/]+\/crates\/rmcp\/src\/model\.rs$/.test(u ?? ""));
  if (modelUrl) {
    const m = recordSource(modelUrl, await obtain(modelUrl), { fact: "rmcp-model" });
    if (m.status === 200) {
      const t = textOf(m.buf);
      facts.rmcp.protocol_versions = [...new Set([...t.matchAll(/Self\(Cow::Borrowed\("(20\d\d-\d\d-\d\d)"\)\)/g)].map((x) => x[1]))];
      facts.rmcp.constants = {
        LATEST: /pub const LATEST: Self = Self::V_(\d{4}_\d\d_\d\d);/.exec(t)?.[1]?.replace(/_/g, "-") ?? null,
        NO_INITIALIZE: /pub const NO_INITIALIZE: Self = Self::V_(\d{4}_\d\d_\d\d);/.exec(t)?.[1]?.replace(/_/g, "-") ?? null,
        STANDARD_HEADERS: /pub const STANDARD_HEADERS: Self = Self::V_(\d{4}_\d\d_\d\d);/.exec(t)?.[1]?.replace(/_/g, "-") ?? null,
      };
    }
    const cargoUrl = modelUrl.replace(/src\/model\.rs$/, "Cargo.toml");
    const mc = recordSource(cargoUrl, await obtain(cargoUrl), { fact: "rmcp-features" });
    if (mc.status === 200) {
      const feats = tomlSection(textOf(mc.buf), "features");
      facts.rmcp.features = featureNames(feats);
      const d = /^default\s*=\s*\[([^\]]*)\]/m.exec(feats);
      facts.rmcp.default_features = d ? [...d[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]) : [];
    }
  }

  // 其余引用地址：逐个抓取，只记状态、字节与摘要。GitHub 接口另记结构化结果。
  const derived = new Set(sources.map((s) => s.url));
  const rest = [...cited].filter((u) => !derived.has(u));
  await pool(rest, async (url) => {
    const isApi = url.startsWith("https://api.github.com/");
    const r = await obtain(url, isApi ? "application/vnd.github+json" : undefined);
    recordSource(url, r);
    if (r.status === 200 && isApi) {
      try {
        const j = JSON.parse(textOf(r.buf));
        if (/\/license$/.test(url)) facts.github[url] = { spdx: j.license?.spdx_id ?? null, name: j.license?.name ?? null };
        else if (/\/releases\/latest$/.test(url)) facts.github[url] = { tag: j.tag_name ?? null, published_at: j.published_at ?? null };
        else if (/\/git\/trees\//.test(url)) facts.github[url] = { truncated: !!j.truncated, paths: (j.tree ?? []).length };
        else if (/\/repos\/[^/]+\/[^/]+$/.test(url)) facts.github[url] = { spdx: j.license?.spdx_id ?? null, default_branch: j.default_branch ?? null, pushed_at: j.pushed_at ?? null };
      } catch {
        facts.github[url] = { parsed: false };
      }
      return;
    }
    // npm 最新版元数据：记下版本与许可，供“整体开源”一类结论与注册表登记对照。
    if (r.status === 200 && /^https:\/\/registry\.npmjs\.org\/[^/]+\/latest$/.test(url)) {
      try {
        const j = JSON.parse(textOf(r.buf));
        facts.npm_latest[url] = { version: j.version ?? null, license: normalizeLicense(j.license) };
      } catch {
        facts.npm_latest[url] = { parsed: false };
      }
    }
  });

  // PRD 第 16 节表中的原始地址：引用地址抓取结束后逐个探测并如实记录；不可达时由决策记录写明替代来源。
  facts.prd_urls = [];
  for (const url of prdFacts(rootDir).refs.flatMap((r) => r.urls)) {
    const done = sources.find((s) => s.url === url);
    if (done) {
      facts.prd_urls.push({ url, ok: done.ok, status: done.status, error: done.error ?? null });
      continue;
    }
    const r = await obtain(url, undefined, 30000);
    facts.prd_urls.push({ url, ok: r.status === 200, status: r.status, error: r.status === 200 ? null : r.error ?? null });
  }

  sources.sort((a, b) => (a.url < b.url ? -1 : 1));
  pkgResults.sort((a, b) => (a.registry + a.name < b.registry + b.name ? -1 : 1));
  const { utc, local } = stamp(startedAt);
  const snapshot = { schema: SCHEMA, fetched_at_utc: utc, fetched_at_local: local, fetched_on: local.slice(0, 10), user_agent: UA, packages: pkgResults, sources, facts, counts: { packages: pkgResults.length, sources: sources.length, sources_failed: sources.filter((s) => !s.ok).length } };
  const out = args.out ?? path.join(rootDir, ARCH_DIR, SNAPSHOT_FILE);
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.writeFileSync(out, JSON.stringify(snapshot, null, 2) + "\n");
  const citedFailed = sources.filter((s) => !s.ok && cited.has(s.url)).map((s) => s.url);
  log({ ok: citedFailed.length === 0, op: "fetch", snapshot: path.relative(rootDir, out).split(path.sep).join("/"), ...snapshot.counts, sqlite: facts.sqlite.version ?? null, wal_releases_with_mentions: (facts.sqlite.wal_mentions ?? []).length, window: facts.sqlite.window ?? null, rust: facts.rust, cited_failed: citedFailed, sha256: sha256FileOf(out) });
  return citedFailed.length ? 3 : 0;
}

const sha256FileOf = (file) => sha256(fs.readFileSync(file));

function doSync() {
  const read = (name) => readJsonFile(path.join(rootDir, ARCH_DIR, name));
  const deps = read("dependencies.json");
  const sqlite = read("sqlite.json");
  const mcp = read("mcp.json");
  const snap = read(SNAPSHOT_FILE);
  const bad = Object.entries({ dependencies: deps, sqlite, mcp, snapshot: snap })
    .filter(([, r]) => !r.ok)
    .map(([k]) => k);
  if (bad.length) {
    log({ ok: false, code: "UNREADABLE", files: bad });
    return 2;
  }
  const fx = snap.data.facts ?? {};
  const byKey = new Map(snap.data.packages.filter((p) => p.ok).map((p) => [`${p.registry}:${p.name}`, p]));
  const problems = [];
  const rust = fx.rust ?? {};

  // 依赖：版本与许可取自注册表快照；工具链组件取自稳定通道清单。
  for (const e of deps.data) {
    if (e.kind === "toolchain" && typeof rust[e.id] === "string") {
      e.candidate_version = rust[e.id].split(" ")[0];
      // 工具链组件没有注册表发布日期：记稳定通道清单的日期。
      e.published_at = null;
      e.manifest_date = rust.manifest_date ?? null;
      continue;
    }
    if (!e.registry) continue;
    const p = byKey.get(`${e.registry}:${e.name}`);
    if (!p) {
      problems.push(`快照中没有 ${e.registry}:${e.name}`);
      continue;
    }
    e.candidate_version = p.latest;
    e.license = p.license;
    e.msrv = p.msrv;
    e.repository = p.repository;
    // 发布日期只有 crate 有；npm 包另记注册表文档的最近修改时间。
    e.published_at = p.published_at ?? null;
    if (p.registry_modified_at) e.registry_modified_at = p.registry_modified_at;
    else delete e.registry_modified_at;
  }

  // SQLite：候选版本与 WAL 具名修复取自快照事实；解析不出修复版本即视为不同步。
  const sq = fx.sqlite ?? {};
  if (!sq.version || !sq.rusqlite_version || !sq.source_id) problems.push("快照缺少 SQLite 版本事实，先运行 fetch");
  else {
    sqlite.data.rusqlite_version = sq.rusqlite_version;
    sqlite.data.candidate_version = sq.version;
    sqlite.data.source_id = sq.source_id;
    sqlite.data.header_source.url = `https://raw.githubusercontent.com/rusqlite/rusqlite/v${sq.rusqlite_version}/libsqlite3-sys/sqlite3/sqlite3.h`;
    const sent = sq.wal_doc?.sentences ?? [];
    const joined = sent.join(" ");
    const fix = /from (\d+\.\d+\.\d+) \([^)]*\) through (\d+\.\d+\.\d+) \([^)]*\)\. It is fixed in version (\d+\.\d+\.\d+) \(([^)]*)\)/.exec(joined);
    const back = /releases:\s*([\d.]+)\s+and\s+([\d.]+)/.exec(joined);
    if (!fix || !back) problems.push("WAL 文档中未解析出 WAL 重置缺陷的修复版本");
    else {
      sqlite.data.wal.named_fixes = [
        {
          name: "WAL 重置缺陷",
          source_name: "WAL-reset bug",
          affected_from: fix[1],
          affected_through: fix[2],
          fixed_in: fix[3],
          fixed_on: fix[4],
          backports: [back[1], back[2]],
          quotes: sent.filter((x) => /through|Backports/.test(x)),
          included: atLeast(sq.version, fix[3]),
        },
      ];
    }
    sqlite.data.wal.release_log_mentions = sq.wal_mentions ?? [];
  }

  // MCP：SDK 版本与协议版本取自快照事实；来源地址随发布标签更新，变化后须重新抓取。
  const rm = byKey.get("crates:rmcp");
  const rf = fx.rmcp ?? {};
  if (!rm || !rf.protocol_versions || !rf.constants) problems.push("快照缺少 MCP SDK 事实，先运行 fetch");
  else {
    mcp.data.sdk_version = rm.latest;
    mcp.data.protocol_versions = rf.protocol_versions;
    mcp.data.latest_protocol_version = rf.constants.LATEST;
    for (const s of mcp.data.sources) {
      if (/rust-sdk\/[^/]+\/crates\/rmcp\//.test(s.url)) s.url = s.url.replace(/rust-sdk\/[^/]+\//, `rust-sdk/rmcp-v${rm.latest}/`);
    }
  }

  if (problems.length) {
    log({ ok: false, code: "SYNC_MISMATCH", problems, written: false });
    return 3;
  }
  // 三份决策源要么全部更新，要么都不写。
  const out = { "dependencies.json": deps.data, "sqlite.json": sqlite.data, "mcp.json": mcp.data };
  for (const [name, data] of Object.entries(out)) fs.writeFileSync(path.join(rootDir, ARCH_DIR, name), JSON.stringify(data, null, 2) + "\n");
  log({ ok: true, op: "sync", updated: deps.data.filter((e) => e.candidate_version).length, sqlite: sqlite.data.candidate_version, rmcp: mcp.data.sdk_version, named_fixes: sqlite.data.wal.named_fixes.map((x) => x.fixed_in), files: Object.keys(out) });
  return 0;
}

function doCompare(args) {
  if (!args.fresh) {
    log({ ok: false, code: "MISSING_ARG fresh" });
    return 2;
  }
  const a = readJsonFile(path.join(rootDir, ARCH_DIR, SNAPSHOT_FILE));
  const b = readJsonFile(args.fresh);
  if (!a.ok || !b.ok) {
    log({ ok: false, code: "SNAPSHOT_UNREADABLE" });
    return 2;
  }
  const key = (p) => `${p.registry}:${p.name}`;
  const left = new Map(a.data.packages.filter((p) => p.ok).map((p) => [key(p), p]));
  const right = new Map(b.data.packages.filter((p) => p.ok).map((p) => [key(p), p]));
  const drift = [];
  for (const [k, p] of left) {
    const q = right.get(k);
    if (!q) drift.push({ package: k, kind: "新快照中缺失" });
    else if (q.latest !== p.latest || q.license !== p.license) drift.push({ package: k, registered: `${p.latest} ${p.license}`, fresh: `${q.latest} ${q.license}` });
  }
  for (const k of right.keys()) if (!left.has(k)) drift.push({ package: k, kind: "登记快照中缺失" });
  log({ ok: true, op: "compare", registered_on: a.data.fetched_on, fresh_on: b.data.fetched_on, packages: left.size, drift });
  return 0;
}

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  switch (cmd) {
    case "fetch":
      return doFetch(parseArgs(rest));
    case "sync":
      return doSync();
    case "compare":
      return doCompare(parseArgs(rest));
    default:
      log({ ok: false, code: "USAGE", usage: "fetch [--out <file>] | sync | compare --fresh <file>" });
      return 2;
  }
}

// 不用 process.exit 强制退出：内置请求的超时信号留下的异步句柄尚在关闭时强制退出，在 Windows 上会触发
// libuv 断言，进程以异常码结束而不是约定的退出码。改设退出码并让事件循环自然结束。
process.exitCode = await main();
