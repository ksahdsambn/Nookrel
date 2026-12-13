#!/usr/bin/env node
// Nookrel 前后端服务契约自动比对器（T010 C04）。
// 比对 app/contracts/api-contract.json、Rust nookrel-contracts 与前端 app/web/src/contracts/types.ts，
// 任何字段漂移或错误码缺失均以非零退出拦截构建。
import fs from "node:fs";

const args = process.argv.slice(2);
const arg = (name, def) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};

const contractPath = arg("contract", "app/contracts/api-contract.json");
const tsPath = arg("ts", "app/web/src/contracts/types.ts");
const rustApiPath = arg("rust-api", "app/crates/nookrel-contracts/src/api.rs");
const rustLibPath = arg("rust-lib", "app/crates/nookrel-contracts/src/lib.rs");

const contract = JSON.parse(fs.readFileSync(contractPath, "utf8"));
const tsText = fs.readFileSync(tsPath, "utf8");
const rustText = fs.readFileSync(rustApiPath, "utf8") + "\n" + fs.readFileSync(rustLibPath, "utf8");

const problems = [];
const P = (m) => problems.push(m);

// 1. Check all ErrorCodes exist in TS and Rust (PascalCase in Rust enum)
const toPascal = (s) => s.toLowerCase().split("_").map((w) => w[0].toUpperCase() + w.slice(1)).join("");
for (const code of contract.error_codes) {
  if (!tsText.includes(`"${code}"`)) P(`前端 TS 缺少错误码：${code}`);
  const pascal = toPascal(code);
  if (!new RegExp(`\\b${pascal}\\b`).test(rustText)) P(`Rust 契约缺少错误码变体：${pascal} (${code})`);
}

// 2. Check every struct/interface field matches in both TS and Rust
function extractBlock(text, headerRe) {
  const m = headerRe.exec(text);
  if (!m) return null;
  const start = text.indexOf("{", m.index);
  let depth = 0;
  for (let i = start; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}") {
      depth--;
      if (depth === 0) return text.slice(start + 1, i);
    }
  }
  return null;
}

for (const [typeName, expectedFields] of Object.entries(contract.types)) {
  const tsBlock = extractBlock(tsText, new RegExp(`export\\s+interface\\s+${typeName}(?:<[^>]+>)?\\s*\\{`));
  const rustBlock = extractBlock(rustText, new RegExp(`pub\\s+struct\\s+${typeName}(?:<[^>]+>)?\\s*\\{`));
  if (!tsBlock) P(`前端 TS 缺少接口定义：${typeName}`);
  if (!rustBlock) P(`Rust 契约缺少结构体定义：${typeName}`);
  if (tsBlock) {
    const tsFields = [...tsBlock.matchAll(/^\s*([a-zA-Z0-9_]+)\??\s*:/gm)].map((m) => m[1]);
    for (const f of expectedFields) if (!tsFields.includes(f)) P(`前端 TS ${typeName} 缺少字段：${f}`);
    for (const f of tsFields) if (!expectedFields.includes(f)) P(`前端 TS ${typeName} 出现漂移字段：${f}`);
  }
  if (rustBlock) {
    const rustFields = [...rustBlock.matchAll(/^\s*pub\s+([a-zA-Z0-9_]+)\s*:/gm)].map((m) => m[1]);
    for (const f of expectedFields) if (!rustFields.includes(f)) P(`Rust ${typeName} 缺少字段：${f}`);
    for (const f of rustFields) if (!expectedFields.includes(f)) P(`Rust ${typeName} 出现漂移字段：${f}`);
  }
}

const ok = problems.length === 0;
console.log(JSON.stringify({ ok, types_checked: Object.keys(contract.types).length, error_codes: contract.error_codes.length, problems }));
process.exit(ok ? 0 : 1);
