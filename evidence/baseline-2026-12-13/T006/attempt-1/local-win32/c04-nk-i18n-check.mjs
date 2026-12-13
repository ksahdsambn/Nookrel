#!/usr/bin/env node
// Nookrel 双语资源与分包核对器（T005 C06/C10，T006 接入自动检查）。
// 用法：node tools/nk-i18n-check.mjs [--locales app/web/src/i18n/locales] [--dist .nk-work/T005/web-dist/dist]
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
const arg = (name, def = null) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};

const localesDir = arg("locales", "app/web/src/i18n/locales");
const distDir = arg("dist", null);
const srcDir = arg("src", null);
const problems = [];
const P = (msg) => problems.push(msg);

const ID_RE = /^[a-z][a-z0-9]*(\.[a-z][a-z0-9_]*){2,4}$/;
const PARAM_NAME_RE = /^[a-z][A-Za-z0-9]*$/;
const ALLOWED_FORMATS = new Set(["number", "integer", "percent", "date", "time", "datetime", "plural"]);

function extractMeta(template) {
  const params = new Set();
  const plurals = [];
  // Find plural blocks first
  const pluralRe = /\{([A-Za-z0-9_]+),\s*plural,\s*((?:[a-z]+\s*\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}\s*)+)\}/g;
  let m;
  let stripped = template;
  while ((m = pluralRe.exec(template)) !== null) {
    const [, varName, body] = m;
    params.add(varName);
    const cats = new Set();
    const formRe = /([a-z]+)\s*\{((?:[^{}]|\{[^{}]*\})*)\}/g;
    let fm;
    while ((fm = formRe.exec(body)) !== null) {
      cats.add(fm[1]);
      // extract inner placeholders
      const innerRe = /\{([A-Za-z0-9_]+)(?:,\s*([a-z]+)(?:,\s*[a-z]+)?)?\}/g;
      let im;
      while ((im = innerRe.exec(fm[2])) !== null) {
        params.add(im[1]);
        if (im[2] && !ALLOWED_FORMATS.has(im[2])) P(`不支持的格式函数：${im[2]}`);
      }
    }
    plurals.push({ varName, cats: [...cats].sort() });
    stripped = stripped.replace(m[0], "");
  }
  const phRe = /\{([A-Za-z0-9_]+)(?:,\s*([a-z]+)(?:,\s*[a-z]+)?)?\}/g;
  while ((m = phRe.exec(stripped)) !== null) {
    params.add(m[1]);
    if (m[2] && !ALLOWED_FORMATS.has(m[2])) P(`不支持的格式函数：${m[2]}`);
  }
  return { params: [...params].sort(), plurals };
}

if (!fs.existsSync(localesDir)) {
  P(`语言目录不存在：${localesDir}`);
} else {
  const files = fs.readdirSync(localesDir).filter((f) => f.endsWith(".json")).sort();
  if (JSON.stringify(files) !== JSON.stringify(["en.json", "zh-CN.json"])) {
    P(`只允许 zh-CN.json 与 en.json，实际发现：${JSON.stringify(files)}`);
  }
  const zhPath = path.join(localesDir, "zh-CN.json");
  const enPath = path.join(localesDir, "en.json");
  if (fs.existsSync(zhPath) && fs.existsSync(enPath)) {
    const zh = JSON.parse(fs.readFileSync(zhPath, "utf8"));
    const en = JSON.parse(fs.readFileSync(enPath, "utf8"));
    const zhKeys = Object.keys(zh).sort();
    const enKeys = Object.keys(en).sort();
    for (const k of zhKeys) {
      if (!ID_RE.test(k)) P(`消息标识不合规（zh-CN）：${k}`);
      if (!(k in en)) P(`en.json 缺少译文：${k}`);
    }
    for (const k of enKeys) {
      if (!ID_RE.test(k)) P(`消息标识不合规（en）：${k}`);
      if (!(k in zh)) P(`zh-CN.json 缺少译文：${k}`);
    }
    for (const k of zhKeys) {
      if (!(k in en)) continue;
      if (typeof zh[k] !== "string" || !zh[k].trim()) P(`zh-CN.json 条目为空：${k}`);
      if (typeof en[k] !== "string" || !en[k].trim()) P(`en.json 条目为空：${k}`);
      const zm = extractMeta(String(zh[k]));
      const em = extractMeta(String(en[k]));
      for (const p of [...zm.params, ...em.params]) {
        if (!PARAM_NAME_RE.test(p)) P(`参数名不合规（${k}）：${p}`);
      }
      if (JSON.stringify(zm.params) !== JSON.stringify(em.params)) {
        P(`参数集合不一致（${k}）：zh-CN=${JSON.stringify(zm.params)}，en=${JSON.stringify(em.params)}`);
      }
      if (zm.plurals.length !== em.plurals.length) {
        P(`复数块数量不一致（${k}）`);
      } else {
        for (let i = 0; i < zm.plurals.length; i++) {
          if (zm.plurals[i].varName !== em.plurals[i].varName) {
            P(`复数计数参数不一致（${k}）：${zm.plurals[i].varName} vs ${em.plurals[i].varName}`);
          }
          if (JSON.stringify(zm.plurals[i].cats) !== JSON.stringify(["other"])) {
            P(`zh-CN 复数类别须仅含 other（${k}）：${JSON.stringify(zm.plurals[i].cats)}`);
          }
          if (JSON.stringify(em.plurals[i].cats) !== JSON.stringify(["one", "other"])) {
            P(`en 复数类别须含 one 与 other（${k}）：${JSON.stringify(em.plurals[i].cats)}`);
          }
        }
      }
    }
  }
}

if (distDir) {
  if (!fs.existsSync(distDir)) {
    P(`构建产物目录不存在：${distDir}`);
  } else {
    const assetsDir = path.join(distDir, "assets");
    const assets = fs.existsSync(assetsDir) ? fs.readdirSync(assetsDir) : [];
    const zhChunk = assets.find((f) => /^locale-zh-CN-.*\.js$/.test(f));
    const enChunk = assets.find((f) => /^locale-en-.*\.js$/.test(f));
    const entryJs = assets.find((f) => /^index-.*\.js$/.test(f));
    if (!zhChunk) P("dist/assets 缺少独立语言块 locale-zh-CN-*.js");
    if (!enChunk) P("dist/assets 缺少独立语言块 locale-en-*.js");
    if (!entryJs) P("dist/assets 缺少入口脚本 index-*.js");
    if (entryJs) {
      const entryText = fs.readFileSync(path.join(assetsDir, entryJs), "utf8");
      if (entryText.includes("服务已就绪") || entryText.includes("Service ready")) {
        P("入口脚本内联了完整语言目录，未按语言分包");
      }
    }
    const forbiddenUrl = /https?:\/\/(?:fonts\.googleapis\.com|fonts\.gstatic\.com|translate\.googleapis\.com|unpkg\.com|cdn\.jsdelivr\.net)/i;
    const walk = (dir) => {
      for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, ent.name);
        if (ent.isDirectory()) walk(full);
        else {
          const text = fs.readFileSync(full, "utf8");
          if (forbiddenUrl.test(text)) P(`构建产物包含禁止的外部字体或翻译地址：${full}`);
        }
      }
    };
    walk(distDir);
  }
}

if (srcDir) {
  if (!fs.existsSync(srcDir)) {
    P(`前端源码目录不存在：${srcDir}`);
  } else {
    const ALLOWED_LITERALS = new Set(["Nookrel", "简体中文", "English"]);
    const walkSvelte = (dir) => {
      for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, ent.name);
        if (ent.isDirectory()) walkSvelte(full);
        else if (ent.name.endsWith(".svelte")) {
          const raw = fs.readFileSync(full, "utf8");
          // Strip <script>...</script>, <style>...</style>, comments, mustache expressions, and HTML tags
          const markup = raw
            .replace(/<script[\s\S]*?<\/script>/gi, "")
            .replace(/<style[\s\S]*?<\/style>/gi, "")
            .replace(/<!--[\s\S]*?-->/g, "")
            .replace(/\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}/g, " ")
            .replace(/<[^>]+>/g, "\n");
          for (const line of markup.split(/\r?\n/)) {
            const text = line.trim();
            if (!text || ALLOWED_LITERALS.has(text)) continue;
            if (/[\u4e00-\u9fff]|[A-Za-z]{2,}/.test(text)) {
              P(`Svelte 模板包含未本地化硬编码文案（${path.basename(full)}）：${text}`);
            }
          }
        }
      }
    };
    walkSvelte(srcDir);
  }
}

const ok = problems.length === 0;
console.log(JSON.stringify({ ok, locales_dir: localesDir, dist_dir: distDir, src_dir: srcDir, problems }));
process.exit(ok ? 0 : 1);
