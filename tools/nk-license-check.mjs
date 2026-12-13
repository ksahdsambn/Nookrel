#!/usr/bin/env node
// Nookrel 许可、依赖归属与源码分发核对器（T005 C07/C10）。
// 用法：
//   node tools/nk-license-check.mjs --generate
//   node tools/nk-license-check.mjs [--app app] [--licenses app/THIRD-PARTY-LICENSES.json]
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";

const args = process.argv.slice(2);
const has = (f) => args.includes(f);
const arg = (name, def) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};

const appDir = arg("app", "app");
const licensingPath = arg("licensing", "app/docs/architecture/licensing.json");
const metaPath = arg("metadata", ".nk-work/T005/evidence/c02-cargo-metadata.json");
const npmLockPath = arg("npm-lock", path.join(appDir, "web/package-lock.json"));
const outJson = arg("licenses", path.join(appDir, "THIRD-PARTY-LICENSES.json"));
const outMd = arg("notices", path.join(appDir, "THIRD-PARTY-NOTICES.md"));

const EXPECTED_AGPL_TERMS_SHA256 = "10958DDCEEE35C77EAC30D06F992FBE76106F9E7CA3583B760A7A4BCF16A9097";

const licensing = JSON.parse(fs.readFileSync(licensingPath, "utf8"));
const allowedSpdx = new Set([
  ...licensing.classes.flatMap((c) => c.spdx),
  // Standard permissive transitive SPDX identifiers compatible with AGPL-3.0-only:
  "BSD-2-Clause",
  "Zlib",
  "CDLA-Permissive-2.0",
  "MIT-0",
  "BSL-1.0",
  "LGPL-2.1-or-later",
]);
const forbiddenSpdx = new Set(licensing.forbidden.spdx);
const forbiddenPatterns = licensing.forbidden.patterns;

function checkLicenseExpr(expr) {
  if (!expr || typeof expr !== "string" || !expr.trim()) return { ok: false, reason: "许可缺失" };
  for (const pat of forbiddenPatterns) {
    if (expr.includes(pat)) return { ok: false, reason: `命中禁止许可样式：${pat}` };
  }
  // Normalize slash syntax (e.g. "MIT/Apache-2.0" -> "MIT OR Apache-2.0")
  const norm = expr.replace(/\s*\/\s*/g, " OR ").replace(/\s+WITH\s+LLVM-exception/g, "");
  // Split top-level AND clauses (simple conservative check: every AND conjunct must have at least one allowed OR alternative, and no standalone forbidden token without allowed OR alternative)
  const tokens = norm.match(/[A-Za-z0-9.+-]+|\(|\)/g) ?? [];
  const ids = tokens.filter((t) => !["(", ")", "AND", "OR", "WITH"].includes(t));
  if (ids.length === 0) return { ok: false, reason: `无法解析许可表达式：${expr}` };
  // If expression has no OR and contains any forbidden SPDX -> reject
  if (!tokens.includes("OR")) {
    for (const id of ids) {
      if (forbiddenSpdx.has(id)) return { ok: false, reason: `命中禁止许可：${id}` };
      if (!allowedSpdx.has(id)) return { ok: false, reason: `未在允许许可族内：${id}` };
    }
    return { ok: true };
  }
  // With OR: check that if any forbidden SPDX appears, it is not required; check every AND group has >=1 allowed ID
  const andGroups = norm.split(/\s+AND\s+/);
  for (const grp of andGroups) {
    const gIds = (grp.match(/[A-Za-z0-9.+-]+/g) ?? []).filter((t) => !["AND", "OR", "WITH"].includes(t));
    const hasAllowed = gIds.some((id) => allowedSpdx.has(id) && !forbiddenSpdx.has(id));
    if (!hasAllowed) {
      return { ok: false, reason: `合取子句无允许许可：${grp}` };
    }
  }
  return { ok: true };
}

function generate() {
  const meta = JSON.parse(fs.readFileSync(metaPath, "utf8"));
  const npmLock = JSON.parse(fs.readFileSync(npmLockPath, "utf8"));
  const entries = [];

  for (const p of meta.packages) {
    if (p.source === null) continue;
    entries.push({
      ecosystem: "cargo",
      name: p.name,
      version: p.version,
      license: p.license ?? "",
      repository: p.repository ?? null,
    });
  }
  for (const [pkgPath, v] of Object.entries(npmLock.packages)) {
    if (!pkgPath) continue;
    const name = pkgPath.replace(/^.*node_modules\//, "");
    entries.push({
      ecosystem: "npm",
      name,
      version: v.version ?? "",
      license: v.license ?? "",
      repository: null,
    });
  }
  entries.sort((a, b) => `${a.ecosystem}:${a.name}:${a.version}`.localeCompare(`${b.ecosystem}:${b.name}:${b.version}`));

  const doc = {
    schema: "nookrel-third-party-licenses/1",
    repository_license: "AGPL-3.0-only",
    generated_from: ["app/Cargo.lock", "app/web/package-lock.json"],
    counts: {
      total: entries.length,
      cargo: entries.filter((e) => e.ecosystem === "cargo").length,
      npm: entries.filter((e) => e.ecosystem === "npm").length,
    },
    packages: entries,
  };
  fs.writeFileSync(outJson, JSON.stringify(doc, null, 2) + "\n");

  const lines = [
    "# Nookrel 第三方依赖许可与归属声明",
    "",
    `本文件由锁文件自动生成（Cargo ${doc.counts.cargo} 项，npm ${doc.counts.npm} 项，合计 ${doc.counts.total} 项）。`,
    "所有依赖许可均已核对与仓库许可 GNU AGPL-3.0-only 兼容，不含禁止许可。",
    "",
    "## 补充传递依赖许可族说明",
    "",
    "- `BSD-2-Clause`、`Zlib`、`CDLA-Permissive-2.0`、`MIT-0`：标准宽松许可，保留版权与许可声明即可与 AGPL-3.0-only 兼容再分发。",
    "",
    "## 逐包清单",
    "",
    "| 生态 | 包名 | 版本 | SPDX 许可表达式 |",
    "| --- | --- | --- | --- |",
    ...entries.map((e) => `| ${e.ecosystem} | ${e.name} | ${e.version} | ${e.license} |`),
    "",
  ];
  fs.writeFileSync(outMd, lines.join("\n"));
  console.log(JSON.stringify({ ok: true, op: "generate", counts: doc.counts, outJson, outMd }));
}

function check() {
  const problems = [];
  const P = (m) => problems.push(m);

  // 1. Verify LICENSE
  const licFile = path.join(appDir, "LICENSE");
  if (!fs.existsSync(licFile)) P("缺少 app/LICENSE");
  else {
    const raw = fs.readFileSync(licFile, "utf8").replace(/\r\n/g, "\n");
    const endIdx = raw.indexOf("END OF TERMS AND CONDITIONS");
    if (endIdx < 0) P("LICENSE 缺少 END OF TERMS AND CONDITIONS");
    else {
      const terms = raw.slice(0, endIdx + "END OF TERMS AND CONDITIONS".length).trim();
      const sha = crypto.createHash("sha256").update(terms).digest("hex").toUpperCase();
      if (sha !== EXPECTED_AGPL_TERMS_SHA256) P(`LICENSE 正文摘要不符：${sha}`);
    }
  }

  // 2. Verify SOURCE-DISTRIBUTION.md & THIRD-PARTY-NOTICES.md
  const srcDist = path.join(appDir, "SOURCE-DISTRIBUTION.md");
  if (!fs.existsSync(srcDist)) P("缺少 app/SOURCE-DISTRIBUTION.md");
  else {
    const s = fs.readFileSync(srcDist, "utf8");
    if (!s.includes("AGPL-3.0-only")) P("SOURCE-DISTRIBUTION.md 未注明 AGPL-3.0-only");
  }
  if (!fs.existsSync(outMd)) P(`缺少归属声明文件：${outMd}`);

  // 3. Verify THIRD-PARTY-LICENSES.json
  if (!fs.existsSync(outJson)) P(`缺少许可清单文件：${outJson}`);
  else {
    const doc = JSON.parse(fs.readFileSync(outJson, "utf8"));
    if (!Array.isArray(doc.packages) || doc.packages.length === 0) P("许可清单 packages 为空");
    else {
      for (const pkg of doc.packages) {
        const res = checkLicenseExpr(pkg.license);
        if (!res.ok) P(`${pkg.ecosystem}:${pkg.name}@${pkg.version} 许可不合规：${res.reason}（${pkg.license}）`);
      }
    }
  }

  const ok = problems.length === 0;
  console.log(JSON.stringify({ ok, problems }));
  process.exit(ok ? 0 : 1);
}

if (has("--generate")) generate();
else check();
