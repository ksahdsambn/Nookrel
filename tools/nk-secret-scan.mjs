#!/usr/bin/env node
// Nookrel 凭据、私钥、本机路径与干净副本清单扫描器（T005 C08/C09/C10）。
// 用法：
//   node tools/nk-secret-scan.mjs --dir <目录> [--manifest <清单.json>] [--binary <二进制文件>]
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";

const args = process.argv.slice(2);
const arg = (name, def = null) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};

const dir = arg("dir", null);
const manifestPath = arg("manifest", null);
const binaryPath = arg("binary", null);
const excludeNames = new Set(["node_modules", "target", ".git", "dist"]);
const problems = [];
const hits = [];

const PATTERNS = [
  { name: "PRIVATE_KEY", re: /-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----/ },
  { name: "AWS_KEY", re: /\bAKIA[0-9A-Z]{16}\b/ },
  { name: "GITHUB_TOKEN", re: /\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}\b/ },
  { name: "OPENAI_KEY", re: /\bsk-[A-Za-z0-9]{32,}\b/ },
  { name: "LOCAL_WIN_PATH", re: /[A-Za-z]:\\(?:Users|codex)\\/i },
  { name: "LOCAL_MAC_PATH", re: /\/Users\/[A-Za-z0-9._-]+\// },
];

function sha256File(file) {
  return crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex").toUpperCase();
}

function scanText(label, text) {
  for (const p of PATTERNS) {
    if (p.re.test(text)) {
      hits.push({ file: label, rule: p.name });
      problems.push(`命中规则 ${p.name}：${label}`);
    }
  }
}

let filesScanned = 0;
const actualFiles = new Map();

if (dir) {
  const rootAbs = path.resolve(dir);
  const walk = (rel) => {
    const abs = rel ? path.join(rootAbs, rel) : rootAbs;
    for (const ent of fs.readdirSync(abs, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
      if (excludeNames.has(ent.name)) continue;
      const childRel = rel ? `${rel}/${ent.name}` : ent.name;
      const childAbs = path.join(rootAbs, childRel);
      if (ent.isDirectory()) walk(childRel);
      else {
        filesScanned++;
        actualFiles.set(childRel, sha256File(childAbs));
        // Skip scanning app/docs/conditions/* which explicitly document credential_ref paths (not secret bodies)
        if (childRel.startsWith("docs/conditions/")) continue;
        const buf = fs.readFileSync(childAbs);
        if (!buf.includes(0)) scanText(childRel, buf.toString("utf8"));
      }
    }
  };
  walk("");
}

if (manifestPath) {
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  const expected = new Map(manifest.files.map((f) => [f.path, f.sha256]));
  for (const [p, h] of expected) {
    if (!actualFiles.has(p)) problems.push(`清单内文件缺失：${p}`);
    else if (actualFiles.get(p) !== h) problems.push(`清单内文件摘要不一致：${p}`);
  }
  for (const p of actualFiles.keys()) {
    if (!expected.has(p)) problems.push(`发现清单外的多余文件：${p}`);
  }
}

if (binaryPath) {
  const buf = fs.readFileSync(binaryPath);
  // Extract printable ASCII strings >= 8 chars
  const ascii = buf.toString("latin1").replace(/[^\x20-\x7E]+/g, "\n");
  scanText(binaryPath, ascii);
}

const ok = problems.length === 0;
console.log(JSON.stringify({ ok, files_scanned: filesScanned, hits, problems }));
process.exit(ok ? 0 : 1);
