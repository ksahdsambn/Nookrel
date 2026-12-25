#!/usr/bin/env node
// Verify 100% bilingual key & {placeholder} parity across locales/{zh-CN,en}.json
// and all modules/*-{zh-CN,en}.json catalogs, and guard .svelte files against
// inline `uiText(` regressions.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const i18nDir = path.join(repoRoot, "app", "web", "src", "i18n");
const localesDir = path.join(i18nDir, "locales");
const modulesDir = path.join(i18nDir, "modules");
const webSrcDir = path.join(repoRoot, "app", "web", "src");

function extractPlaceholders(template) {
  // Extract top-level `{name}` or `{name, type, ...}` placeholders while handling nested ICU braces
  const out = new Set();
  let depth = 0;
  let tokenStart = -1;
  for (let i = 0; i < template.length; i++) {
    const ch = template[i];
    if (ch === "{") {
      if (depth === 0) {
        tokenStart = i + 1;
      }
      depth++;
    } else if (ch === "}") {
      if (depth === 1 && tokenStart >= 0) {
        const inner = template.slice(tokenStart, i).trim();
        const name = inner.split(/[,\s]/)[0]?.trim();
        if (name && /^[a-z][A-Za-z0-9_]*$/.test(name)) {
          out.add(name);
        }
        tokenStart = -1;
      }
      if (depth > 0) depth--;
    }
  }
  return [...out].sort();
}

const errors = [];
let totalPairsChecked = 0;
let totalKeysChecked = 0;

function checkCatalogPair(label, zhPath, enPath) {
  if (!fs.existsSync(zhPath)) {
    errors.push(`[${label}] Missing zh-CN catalog: ${zhPath}`);
    return;
  }
  if (!fs.existsSync(enPath)) {
    errors.push(`[${label}] Missing en catalog: ${enPath}`);
    return;
  }
  const zh = JSON.parse(fs.readFileSync(zhPath, "utf8"));
  const en = JSON.parse(fs.readFileSync(enPath, "utf8"));
  const zhKeys = Object.keys(zh).sort();
  const enKeys = Object.keys(en).sort();
  const zhSet = new Set(zhKeys);
  const enSet = new Set(enKeys);

  for (const k of zhKeys) {
    if (!enSet.has(k)) {
      errors.push(`[${label}] Key "${k}" missing in en catalog`);
    }
  }
  for (const k of enKeys) {
    if (!zhSet.has(k)) {
      errors.push(`[${label}] Key "${k}" missing in zh-CN catalog`);
    }
  }

  for (const k of zhKeys) {
    if (!enSet.has(k)) continue;
    const zv = zh[k];
    const ev = en[k];
    if (typeof zv !== "string" || zv.trim() === "") {
      errors.push(`[${label}] Empty or non-string zh-CN value for "${k}"`);
      continue;
    }
    if (typeof ev !== "string" || ev.trim() === "") {
      errors.push(`[${label}] Empty or non-string en value for "${k}"`);
      continue;
    }
    const zp = extractPlaceholders(zv);
    const ep = extractPlaceholders(ev);
    if (zp.join(",") !== ep.join(",")) {
      errors.push(
        `[${label}] Placeholder mismatch for "${k}": zh-CN={${zp.join(",")}} vs en={${ep.join(",")}}`,
      );
    }
  }

  totalPairsChecked++;
  totalKeysChecked += zhKeys.length;
}

// 1. Core locale catalogs
checkCatalogPair(
  "locales",
  path.join(localesDir, "zh-CN.json"),
  path.join(localesDir, "en.json"),
);

// 2. All module catalogs (`modules/<domain>-{zh-CN,en}.json`)
const moduleFiles = fs.existsSync(modulesDir)
  ? fs.readdirSync(modulesDir).filter((f) => f.endsWith(".json")).sort()
  : [];
const moduleDomains = new Set();
for (const f of moduleFiles) {
  const m = f.match(/^(.+)-(zh-CN|en)\.json$/);
  if (!m) {
    errors.push(`[modules] Unexpected filename in i18n/modules: ${f}`);
    continue;
  }
  moduleDomains.add(m[1]);
}
for (const domain of [...moduleDomains].sort()) {
  checkCatalogPair(
    `modules/${domain}`,
    path.join(modulesDir, `${domain}-zh-CN.json`),
    path.join(modulesDir, `${domain}-en.json`),
  );
}

// 3. Scan .svelte files against inline `uiText(` regressions
const tasksModuleMigrated = moduleDomains.has("tasks");
const LEGACY_TASKS_UITEXT_CEILING = 71;
let legacyTasksUiTextCount = 0;

function scanSvelte(dir) {
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const abs = path.join(dir, ent.name);
    if (ent.isDirectory()) {
      scanSvelte(abs);
    } else if (ent.name.endsWith(".svelte")) {
      const rel = path.relative(webSrcDir, abs).replaceAll("\\", "/");
      const lines = fs.readFileSync(abs, "utf8").split(/\r?\n/);
      lines.forEach((line, idx) => {
        if (/\buiText\s*\(/.test(line)) {
          if (!rel.startsWith("tasks/") || tasksModuleMigrated) {
            errors.push(
              `[svelte] Forbidden inline uiText(...) in ${rel}:${idx + 1} (move copy to i18n JSON catalogs)`,
            );
          } else {
            legacyTasksUiTextCount++;
          }
        }
      });
    }
  }
}
scanSvelte(webSrcDir);

if (!tasksModuleMigrated && legacyTasksUiTextCount > LEGACY_TASKS_UITEXT_CEILING) {
  errors.push(
    `[svelte] New uiText(...) regression in src/tasks/*.svelte: ${legacyTasksUiTextCount} > ${LEGACY_TASKS_UITEXT_CEILING}`,
  );
}

if (errors.length > 0) {
  console.error(`i18n check failed with ${errors.length} error(s):`);
  for (const err of errors) {
    console.error(`  - ${err}`);
  }
  process.exit(1);
}

console.log(
  JSON.stringify({
    ok: true,
    catalogPairs: totalPairsChecked,
    modules: [...moduleDomains].sort(),
    totalKeysPerLocale: totalKeysChecked,
    tasksModuleMigrated,
  }),
);
