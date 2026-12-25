#!/usr/bin/env node
// Verify (or regenerate with `--write`) app/THIRD-PARTY-LICENSES.json and
// app/THIRD-PARTY-NOTICES.md against app/Cargo.lock, app/web/package-lock.json,
// and bundled/ported open-source attributions (`liquid-glass-js`, `GNU Unifont`),
// enforcing zero forbidden licenses (GPL-2.0-only, BUSL/BSL-1.1, SSPL, CC-BY-NC).
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const cargoLockPath = path.join(repoRoot, "app", "Cargo.lock");
const npmLockPath = path.join(repoRoot, "app", "web", "package-lock.json");
const licensesJsonPath = path.join(repoRoot, "app", "THIRD-PARTY-LICENSES.json");
const noticesMdPath = path.join(repoRoot, "app", "THIRD-PARTY-NOTICES.md");
const writeMode = process.argv.includes("--write") || process.argv.includes("--sync");

const REQUIRED_BUNDLED_ATTRIBUTIONS = [
  {
    name: "liquid-glass-js",
    version: "2025",
    license: "MIT",
    copyright: "Copyright (c) 2025 Armagan Amcalar",
    location: "app/web/src/ui/liquidGlass.ts",
    repository: "https://github.com/armagan/liquid-glass-js",
  },
  {
    name: "GNU Unifont",
    version: "16.0.01",
    license: "OFL-1.1",
    copyright: "Copyright (C) 1998-2024 Roman Czyborra, Paul Hardy, Qianqian Fang, and contributors",
    location: "app/assets/fonts/unifont.otf",
    repository: "https://unifoundry.com/unifont/",
  },
];

const KNOWN_CRATE_METADATA = new Map([
  ["ttf-parser", { license: "MIT OR Apache-2.0", repository: "https://github.com/harfbuzz/ttf-parser" }],
  ["subsetter", { license: "MIT OR Apache-2.0", repository: "https://github.com/typst/subsetter" }],
  ["rustc-hash", { license: "Apache-2.0 OR MIT", repository: "https://github.com/rust-lang/rustc-hash" }],
  ["adler2", { license: "0BSD OR MIT OR Apache-2.0", repository: "https://github.com/oyvindln/adler2" }],
  ["miniz_oxide", { license: "MIT OR Zlib OR Apache-2.0", repository: "https://github.com/Frommi/miniz_oxide" }],
]);

const ALLOWED_LICENSE_TOKENS = new Set([
  "MIT",
  "MIT-0",
  "0BSD",
  "Apache-2.0",
  "Apache-2.0 WITH LLVM-exception",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "ISC",
  "Zlib",
  "Unlicense",
  "CC0-1.0",
  "Unicode-3.0",
  "Unicode-DFS-2016",
  "MPL-2.0",
  "OFL-1.1",
  "CDLA-Permissive-2.0",
  "LGPL-2.1-or-later",
  "AGPL-3.0-only",
  "AGPL-3.0-or-later",
  "GPL-3.0-only",
  "GPL-3.0-or-later",
]);

const FORBIDDEN_TOKEN_PATTERNS = [
  /^GPL-2\.0-only$/i,
  /^BUSL/i,
  /^BSL-1\.1$/i,
  /^SSPL/i,
  /^Commons-Clause/i,
  /^CC-BY-NC/i,
  /^UNLICENSED$/i,
  /^UNKNOWN$/i,
  /^PROPRIETARY$/i,
];

function isLicenseCompatible(expr) {
  if (!expr || typeof expr !== "string" || !expr.trim()) return false;
  // Normalize slash disjunctions (`MIT/Apache-2.0`, `Unlicense/MIT`, `Apache-2.0 / MIT`)
  const normalized = expr
    .replace(/\s*\/\s*/g, " OR ")
    .replace(/[()]/g, " ")
    .replace(/\s+/g, " ")
    .trim();

  // An SPDX expression is satisfied if every `AND` clause has at least one `OR` branch
  // that is in ALLOWED_LICENSE_TOKENS and not matching FORBIDDEN_TOKEN_PATTERNS.
  // First split top-level ` OR ` branches; if ANY branch has all its `AND` tokens allowed, compatible!
  const orBranches = normalized.split(/\s+OR\s+/i);
  for (const branch of orBranches) {
    const andTokens = branch.split(/\s+AND\s+/i).map((t) => t.trim()).filter(Boolean);
    if (
      andTokens.length > 0 &&
      andTokens.every(
        (tok) =>
          ALLOWED_LICENSE_TOKENS.has(tok) &&
          !FORBIDDEN_TOKEN_PATTERNS.some((re) => re.test(tok)),
      )
    ) {
      return true;
    }
  }
  return false;
}

function parseCargoLock(text) {
  const pkgs = [];
  const blocks = text.split(/\r?\n\[\[package\]\]\r?\n/).slice(1);
  for (const block of blocks) {
    const name = block.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
    const version = block.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
    const source = block.match(/^source\s*=\s*"([^"]+)"/m)?.[1];
    if (!name || !version) continue;
    // Skip local workspace crates (no registry/git `source`)
    if (!source) continue;
    pkgs.push({ ecosystem: "cargo", name, version });
  }
  pkgs.sort((a, b) =>
    a.name === b.name ? a.version.localeCompare(b.version) : a.name.localeCompare(b.name),
  );
  return pkgs;
}

function parseNpmLock(text) {
  const lock = JSON.parse(text);
  const packagesObj = lock.packages || {};
  const pkgs = [];
  for (const [pkgPath, meta] of Object.entries(packagesObj)) {
    if (!pkgPath || !pkgPath.includes("node_modules/")) continue;
    const idx = pkgPath.lastIndexOf("node_modules/");
    const name = meta.name || pkgPath.slice(idx + "node_modules/".length);
    const version = meta.version;
    if (!name || !version) continue;
    pkgs.push({
      ecosystem: "npm",
      name,
      version,
      license: typeof meta.license === "string" ? meta.license : null,
    });
  }
  pkgs.sort((a, b) =>
    a.name === b.name ? a.version.localeCompare(b.version) : a.name.localeCompare(b.name),
  );
  return pkgs;
}

function loadCargoMetadataMap() {
  const map = new Map();
  try {
    const out = execFileSync(
      "cargo",
      [
        "metadata",
        "--manifest-path",
        path.join(repoRoot, "app", "Cargo.toml"),
        "--format-version",
        "1",
        "--locked",
      ],
      { cwd: repoRoot, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] },
    );
    const meta = JSON.parse(out);
    for (const p of meta.packages || []) {
      map.set(`${p.name}@${p.version}`, {
        license: p.license || null,
        repository: p.repository || null,
      });
    }
  } catch {
    // Offline/no-cargo fallback uses existing THIRD-PARTY-LICENSES.json + KNOWN_CRATE_METADATA
  }
  return map;
}

const cargoPkgs = parseCargoLock(fs.readFileSync(cargoLockPath, "utf8"));
const npmPkgs = parseNpmLock(fs.readFileSync(npmLockPath, "utf8"));

const existingJson = fs.existsSync(licensesJsonPath)
  ? JSON.parse(fs.readFileSync(licensesJsonPath, "utf8"))
  : { packages: [] };
const existingMap = new Map();
for (const p of existingJson.packages || []) {
  existingMap.set(`${p.ecosystem}:${p.name}@${p.version}`, p);
  if (!existingMap.has(`${p.ecosystem}:${p.name}`)) {
    existingMap.set(`${p.ecosystem}:${p.name}`, p);
  }
}

if (writeMode) {
  const cargoMeta = loadCargoMetadataMap();
  const resolvedPackages = [];

  for (const cp of cargoPkgs) {
    const prev =
      existingMap.get(`cargo:${cp.name}@${cp.version}`) ||
      existingMap.get(`cargo:${cp.name}`);
    const cm = cargoMeta.get(`${cp.name}@${cp.version}`);
    const known = KNOWN_CRATE_METADATA.get(cp.name);
    const prevLicense = prev?.license && prev.license !== "UNKNOWN" ? prev.license : null;
    const license = cm?.license || prevLicense || known?.license || "UNKNOWN";
    const repository = cm?.repository ?? prev?.repository ?? known?.repository ?? null;
    resolvedPackages.push({
      ecosystem: "cargo",
      name: cp.name,
      version: cp.version,
      license,
      repository,
    });
  }

  for (const np of npmPkgs) {
    const prev =
      existingMap.get(`npm:${np.name}@${np.version}`) ||
      existingMap.get(`npm:${np.name}`);
    const license = np.license || prev?.license || "UNKNOWN";
    const repository = prev?.repository ?? null;
    resolvedPackages.push({
      ecosystem: "npm",
      name: np.name,
      version: np.version,
      license,
      repository,
    });
  }

  const nextJson = {
    schema: "nookrel-third-party-licenses/1",
    repository_license: "AGPL-3.0-only",
    generated_from: ["app/Cargo.lock", "app/web/package-lock.json"],
    counts: {
      total: resolvedPackages.length,
      cargo: cargoPkgs.length,
      npm: npmPkgs.length,
      bundled: REQUIRED_BUNDLED_ATTRIBUTIONS.length,
    },
    bundled_attributions: REQUIRED_BUNDLED_ATTRIBUTIONS,
    packages: resolvedPackages,
  };
  fs.writeFileSync(licensesJsonPath, `${JSON.stringify(nextJson, null, 2)}\n`, "utf8");

  const mdLines = [
    "# Nookrel 第三方依赖许可与归属声明",
    "",
    `本文件由 \`scripts/check-licenses.mjs\` 依据锁文件与内嵌资源自动生成并核验（Cargo ${cargoPkgs.length} 项，npm ${npmPkgs.length} 项，合计 ${resolvedPackages.length} 项，另含 ${REQUIRED_BUNDLED_ATTRIBUTIONS.length} 项随仓捆绑/移植开源归属）。`,
    "所有依赖与随仓素材许可均已核对与仓库主许可 `GNU AGPL-3.0-only` 兼容，零禁止许可（无 `GPL-2.0-only`、`BUSL/BSL-1.1`、`SSPL`、`CC-BY-NC`）。",
    "",
    "## 随仓移植代码与内嵌字体归属声明",
    "",
    "### 1. `liquid-glass-js`（MIT License）",
    "",
    "- **位置**：`app/web/src/ui/liquidGlass.ts`（折射位移场数学模型移植与适配）",
    "- **上游仓库**：<https://github.com/armagan/liquid-glass-js>",
    "- **版权与许可**：`Copyright (c) 2025 Armagan Amcalar`，采用 **MIT** 许可授权。",
    "",
    "### 2. `GNU Unifont`（SIL Open Font License 1.1 — `OFL-1.1`）",
    "",
    "- **位置**：`app/assets/fonts/unifont.otf`（离线 PDF 导出 TrueType/OpenType 字形子集化嵌入源）",
    "- **上游主页**：<https://unifoundry.com/unifont/>",
    "- **版权与许可**：`Copyright (C) 1998-2024 Roman Czyborra, Paul Hardy, Qianqian Fang, and contributors`，采用 **OFL-1.1** 许可授权（允许随软件捆绑、子集嵌入与再分发，不得单独售卖字体文件本身）。",
    "",
    "## 补充传递依赖许可族说明",
    "",
    "- `BSD-2-Clause`、`BSD-3-Clause`、`ISC`、`Zlib`、`0BSD`、`CDLA-Permissive-2.0`、`MIT-0`、`Unicode-3.0`、`MPL-2.0`、`OFL-1.1`：标准开源宽松/文件级弱著佐权许可，保留版权与许可声明即可与 `AGPL-3.0-only` 兼容再分发。",
    "",
    "## 逐包锁定清单",
    "",
    "| 生态 | 包名 | 版本 | SPDX 许可表达式 |",
    "| --- | --- | --- | --- |",
    ...resolvedPackages.map(
      (p) => `| ${p.ecosystem} | ${p.name} | ${p.version} | ${p.license} |`,
    ),
    "",
  ];
  fs.writeFileSync(noticesMdPath, mdLines.join("\n"), "utf8");
}

// Verification pass
const errors = [];
if (!fs.existsSync(licensesJsonPath)) {
  errors.push("Missing app/THIRD-PARTY-LICENSES.json");
}
if (!fs.existsSync(noticesMdPath)) {
  errors.push("Missing app/THIRD-PARTY-NOTICES.md");
}

if (errors.length === 0) {
  const manifest = JSON.parse(fs.readFileSync(licensesJsonPath, "utf8"));
  const noticesMd = fs.readFileSync(noticesMdPath, "utf8");
  const manifestPkgs = manifest.packages || [];

  const expectedList = [
    ...cargoPkgs.map((p) => `${p.ecosystem}:${p.name}@${p.version}`),
    ...npmPkgs.map((p) => `${p.ecosystem}:${p.name}@${p.version}`),
  ];
  const actualList = manifestPkgs.map((p) => `${p.ecosystem}:${p.name}@${p.version}`);

  const expectedCounts = new Map();
  for (const k of expectedList) expectedCounts.set(k, (expectedCounts.get(k) || 0) + 1);
  const actualCounts = new Map();
  for (const k of actualList) actualCounts.set(k, (actualCounts.get(k) || 0) + 1);

  for (const [k, cnt] of expectedCounts) {
    if ((actualCounts.get(k) || 0) !== cnt) {
      errors.push(
        `Lockfile package ${k} (count=${cnt}) out of sync with THIRD-PARTY-LICENSES.json (count=${actualCounts.get(k) || 0}). Run: node scripts/check-licenses.mjs --write`,
      );
    }
  }
  for (const [k, cnt] of actualCounts) {
    if ((expectedCounts.get(k) || 0) !== cnt) {
      errors.push(
        `Stale package ${k} in THIRD-PARTY-LICENSES.json not present in lockfiles. Run: node scripts/check-licenses.mjs --write`,
      );
    }
  }

  for (const pkg of manifestPkgs) {
    if (!isLicenseCompatible(pkg.license)) {
      errors.push(
        `Forbidden or incompatible license on ${pkg.ecosystem}:${pkg.name}@${pkg.version}: "${pkg.license}"`,
      );
    }
    const mdRow = `| ${pkg.ecosystem} | ${pkg.name} | ${pkg.version} | ${pkg.license} |`;
    if (!noticesMd.includes(mdRow)) {
      errors.push(`Missing row in THIRD-PARTY-NOTICES.md: ${mdRow}`);
    }
  }

  const bundled = manifest.bundled_attributions || [];
  for (const req of REQUIRED_BUNDLED_ATTRIBUTIONS) {
    const found = bundled.find((b) => b.name === req.name && b.license === req.license);
    if (!found) {
      errors.push(
        `Missing required bundled attribution "${req.name}" (${req.license}) in THIRD-PARTY-LICENSES.json`,
      );
    }
    if (!noticesMd.includes(req.name) || !noticesMd.includes(req.license)) {
      errors.push(
        `Missing required bundled attribution "${req.name}" (${req.license}) in THIRD-PARTY-NOTICES.md`,
      );
    }
  }
  if (!noticesMd.includes("Armagan Amcalar")) {
    errors.push('Missing "Armagan Amcalar" copyright attribution for liquid-glass-js in THIRD-PARTY-NOTICES.md');
  }
}

if (errors.length > 0) {
  console.error(`License compliance check failed with ${errors.length} error(s):`);
  for (const err of errors.slice(0, 40)) {
    console.error(`  - ${err}`);
  }
  if (errors.length > 40) {
    console.error(`  ... and ${errors.length - 40} more`);
  }
  process.exit(1);
}

console.log(
  JSON.stringify({
    ok: true,
    writeMode,
    cargo: cargoPkgs.length,
    npm: npmPkgs.length,
    bundled: REQUIRED_BUNDLED_ATTRIBUTIONS.length,
    total: cargoPkgs.length + npmPkgs.length,
  }),
);
