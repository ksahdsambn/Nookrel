#!/usr/bin/env node
// T003 架构与依赖决策核对器的反例：在隔离副本上逐类制造偏差，确认 check 以非零退出并点名该类问题；
// 每类恢复后须重新通过。输出 TAP，任一类不符即退出 1。
//
//   node tools/test/arch-negatives.mjs
//
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { root, SCRATCH_DIR, BASELINE } from "../nk-lib.mjs";
import { ARCH_DIR } from "../nk-arch-lib.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const TOOLS = path.resolve(HERE, "..");
const REAL_ROOT = path.resolve(TOOLS, "..");
const rootDir = root();

// 原样复制一份工具、追踪表源、PRD 与决策源到隔离目录；核对器只读自己目录下的源文件。
function makeIsolated() {
  const dir = path.join(rootDir, SCRATCH_DIR, `arch-negatives-${process.pid}`);
  fs.mkdirSync(path.join(dir, "tools", "trace"), { recursive: true });
  for (const name of fs.readdirSync(TOOLS)) {
    if (/^nk-.*\.mjs$/.test(name)) fs.copyFileSync(path.join(TOOLS, name), path.join(dir, "tools", name));
  }
  for (const name of fs.readdirSync(path.join(TOOLS, "trace"))) fs.copyFileSync(path.join(TOOLS, "trace", name), path.join(dir, "tools", "trace", name));
  fs.copyFileSync(path.join(REAL_ROOT, BASELINE.prd.file), path.join(dir, BASELINE.prd.file));
  const arch = path.join(dir, ARCH_DIR);
  fs.mkdirSync(arch, { recursive: true });
  for (const name of fs.readdirSync(path.join(REAL_ROOT, ARCH_DIR))) fs.copyFileSync(path.join(REAL_ROOT, ARCH_DIR, name), path.join(arch, name));
  return dir;
}

function runCheck(dir) {
  const r = spawnSync(process.execPath, [path.join(dir, "tools", "nk-arch.mjs"), "check"], {
    cwd: rootDir,
    env: { ...process.env, NOOKREL_ROOT: dir },
    encoding: "utf8",
  });
  let problems = null;
  try {
    problems = JSON.parse(r.stdout.trim().split("\n").pop()).problems;
  } catch {
    problems = null;
  }
  return { code: r.status, problems, stderr: r.stderr };
}

// 偏差以对决策源 JSON 的函数表达；目标不存在即脚本自身失效。
const CASES = [
  { id: "A01", title: "缺领域", file: "layers.json", expect: "缺少领域：交互", apply: (j) => void j.layers.splice(j.layers.findIndex((l) => l.name === "交互"), 1) },
  { id: "A02", title: "改写原文", file: "layers.json", expect: "领域 契约 的职责边界与 PRD 原文不一致", apply: (j) => (j.layers.find((l) => l.name === "契约").boundary += "改写") },
  { id: "A03", title: "缺依据", file: "layers.json", expect: "领域 数据：缺少依据", apply: (j) => (j.layers.find((l) => l.name === "数据").basis = []) },
  { id: "A04", title: "缺查阅日期", file: "layers.json", expect: "领域 后端 的依据：缺少查阅日期", apply: (j) => void delete j.layers.find((l) => l.name === "后端").basis[0].accessed },
  { id: "A05", title: "缺限制", file: "layers.json", expect: "领域 文档：缺少限制", apply: (j) => (j.layers.find((l) => l.name === "文档").limits = []) },
  { id: "A06", title: "缺替代候选", file: "layers.json", expect: "领域 网页：缺少替代候选", apply: (j) => (j.layers.find((l) => l.name === "网页").alternatives = []) },
  { id: "A07", title: "缺验证编号", file: "layers.json", expect: "领域 验证：缺少验证编号", apply: (j) => (j.layers.find((l) => l.name === "验证").verify = []) },
  { id: "A08", title: "验证编号无效", file: "layers.json", expect: "领域 本地化：验证编号无效 T999", apply: (j) => (j.layers.find((l) => l.name === "本地化").verify = ["T999"]) },
  {
    id: "A09",
    title: "常驻依赖",
    file: "dependencies.json",
    expect: "登记了常驻依赖：redis（缓存）",
    apply: (j) =>
      void j.push({ id: "cache", kind: "crate", registry: "crates", name: "redis", layer: "数据", prd: ["SQLite 持久作业"], scope: "runtime", decision: "fixed", condition: ["mit"], features: { default: false, enable: [] }, role: "缓存", limits: ["有上限"], alternatives: [], verify: ["T009"], resident: false }),
  },
  { id: "A10", title: "运行时 crate 未关闭默认特性", file: "dependencies.json", expect: "依赖 axum：运行时 crate 未关闭默认特性", apply: (j) => (j.find((e) => e.id === "axum").features.default = true) },
  { id: "A11", title: "许可族未登记再分发条件", file: "licensing.json", expect: "依赖 rustls 的许可 ISC 未归入已登记条件的许可族", apply: (j) => void j.classes.splice(j.classes.findIndex((c) => c.id === "isc"), 1) },
  { id: "A12", title: "不兼容许可", file: "dependencies.json", expect: "出现不兼容或条件不明的许可：GPL-2.0-only", apply: (j) => (j.find((e) => e.id === "serde").license = "GPL-2.0-only") },
  { id: "A13", title: "版本与快照不符", file: "dependencies.json", expect: "依赖 tokio 的版本与快照不符", apply: (j) => (j.find((e) => e.id === "tokio").candidate_version = "0.0.1") },
  { id: "A14", title: "许可与快照不符", file: "dependencies.json", expect: "依赖 serde 的许可与快照不符", apply: (j) => (j.find((e) => e.id === "serde").license = "MIT") },
  { id: "A15", title: "PRD 未提及的运行时依赖", file: "dependencies.json", expect: "PRD 未提及的运行时依赖：blake3", apply: (j) => (j.find((e) => e.id === "blake3").prd = ["需求中未出现的能力"]) },
  { id: "A16", title: "选型列的组件未登记", file: "dependencies.json", expect: "选型列的组件未登记：FTS5", apply: (j) => j.forEach((e) => (e.prd = e.prd.filter((t) => t !== "FTS5"))) },
  { id: "A17", title: "固定领域被标为候选", file: "layers.json", expect: "第 13 节固定的领域被标为候选：数据", apply: (j) => (j.layers.find((l) => l.name === "数据").fixed = false) },
  { id: "A18", title: "候选未实测即标为已确定", file: "dependencies.json", expect: "依赖 uplot：候选组件未实测即标为已确定", apply: (j) => (j.find((e) => e.id === "uplot").resolved = true) },
  { id: "A19", title: "候选缺少实测编号", file: "dependencies.json", expect: "依赖 zip：候选组件缺少同负载实测编号", apply: (j) => (j.find((e) => e.id === "zip").measure = []) },
  { id: "A20", title: "商业功能计为开源", file: "licensing.json", expect: "商业组件 univer 的结论未写明不把商业演示功能计为开源能力", apply: (j) => (j.commercial.find((c) => c.id === "univer").conclusion = "商业插件同样开源") },
  { id: "A21", title: "术语缺英文", file: "glossary.json", expect: "术语缺少英文：成员", apply: (j) => (j.terms[5].en = "") },
  { id: "A22", title: "英文术语冲突", file: "glossary.json", expect: "英文术语冲突：Member 同时对应 成员 与 角色", apply: (j) => (j.terms[6].en = j.terms[5].en) },
  { id: "A23", title: "回退顺序错误", file: "i18n.json", expect: "语言回退顺序应依次为请求语言、主体偏好、简体中文", apply: (j) => (j.fallback_order = ["主体偏好", "请求语言", "简体中文"]) },
  { id: "A24", title: "主导航英文名称数量变化", file: "glossary.json", expect: "四个主导航的英文名称数量或顺序与简体中文不一致", apply: (j) => void delete j.terms[3].nav },
  { id: "A25", title: "镜像列入构建工具", file: "distribution.json", expect: "镜像列入了构建工具或第二服务：构建工具", apply: (j) => void j.image.contents.push("构建工具") },
  { id: "A26", title: "镜像内容缺项", file: "distribution.json", expect: "镜像内容缺少：证书", apply: (j) => void j.image.contents.splice(j.image.contents.indexOf("证书"), 1) },
  { id: "A27", title: "常驻进程数被改", file: "boundaries.json", expect: "单体边界规则 resident_process 的取值应为 1", apply: (j) => (j.rules.find((r) => r.id === "resident_process").value = 2) },
  { id: "A28", title: "禁止清单缺一类", file: "boundaries.json", expect: "常驻依赖禁止清单缺少：缓存", apply: (j) => void j.resident_reject.splice(j.resident_reject.findIndex((r) => r.category === "缓存"), 1) },
  { id: "A29", title: "WAL 修复未包含在候选版本", file: "sqlite.json", expect: "WAL 修复 WAL 重置缺陷 未包含在候选版本", apply: (j) => (j.candidate_version = "3.50.4") },
  { id: "A30", title: "MCP 第二监听端口", file: "mcp.json", expect: "远程 MCP 登记了第二监听端口", apply: (j) => (j.second_listen_port = true) },
  { id: "A31", title: "官方资料缺结论", file: "references.json", expect: "第 16 节官方资料缺少核对结论：§16#5", apply: (j) => void j.rows.splice(j.rows.findIndex((r) => r.clause === "§16#5"), 1) },
  {
    id: "A32",
    title: "PRD 地址不可达且未写明替代来源",
    file: "references.json",
    expect: "不可达且未写明替代来源",
    // 同时把快照里该地址的探测结果改为失败，模拟不可达。
    apply: (j, dir) => {
      const row = j.rows.find((r) => r.clause === "§16#6");
      if (!row.prd_url_note) throw new Error("用例前提：第 16 节 MCP 行应有 prd_url_note");
      delete row.prd_url_note;
      const p = path.join(dir, ARCH_DIR, "registry-snapshot.json");
      const snap = JSON.parse(fs.readFileSync(p, "utf8"));
      const probe = snap.facts.prd_urls.find((x) => x.url.includes("modelcontextprotocol.io"));
      if (!probe) throw new Error("用例前提：快照应有 MCP 规范站的探测记录");
      probe.ok = false;
      probe.status = 0;
      fs.writeFileSync(p, JSON.stringify(snap, null, 2) + "\n");
    },
  },
  { id: "A33", title: "关联条款无落点", file: "boundaries.json", expect: "关联条款未在决策记录中落点", apply: (j) => (j.prd_clauses = j.prd_clauses.filter((c) => c !== "§13/13.1#1")) },
  { id: "A34", title: "仓库许可被改", file: "licensing.json", expect: "仓库许可应为 GNU AGPL 第三版", apply: (j) => (j.repository_license.spdx = "MIT") },
  { id: "A35", title: "字体许可不可嵌入", file: "licensing.json", expect: "不在已登记的可嵌入许可族", apply: (j) => (j.fonts.candidates[0].spdx = "Unknown-1.0") },
  { id: "A36", title: "Excel 验证编号未指向 T081", file: "licensing.json", expect: "Excel 参考环境的验证编号应指向 T081", apply: (j) => (j.excel.verify = ["T171"]) },
  {
    id: "A37",
    title: "FTS5 未启用",
    file: "registry-snapshot.json",
    expect: "内置编译选项缺少 SQLITE_ENABLE_FTS5，FTS5 不可用",
    apply: (j) => (j.facts.sqlite.compile_flags = j.facts.sqlite.compile_flags.filter((x) => x !== "SQLITE_ENABLE_FTS5")),
  },
  { id: "A38", title: "复数类别错误", file: "i18n.json", expect: "简体中文的复数类别应只有 other", apply: (j) => (j.plural.categories["zh-CN"] = ["one", "other"]) },
  {
    id: "A39",
    title: "仓库许可正文与登记不符",
    file: "registry-snapshot.json",
    expect: "仓库许可正文未被识别为 GNU AGPL 第 3 版",
    apply: (j) => (j.facts.license_texts["https://www.gnu.org/licenses/agpl-3.0.html"]["AGPL-3.0-only"] = false),
  },
  {
    id: "A40",
    title: "Univer 许可正文与登记不符",
    file: "registry-snapshot.json",
    expect: "开源部分的许可正文未被识别为 Apache 2.0",
    apply: (j) => (j.facts.license_texts["https://raw.githubusercontent.com/dream-num/univer/dev/LICENSE"]["Apache-2.0"] = false),
  },
  {
    id: "A41",
    title: "仓库接口登记的许可与开源结论不符",
    file: "registry-snapshot.json",
    expect: "仓库接口登记的许可不是 Apache 2.0",
    apply: (j) => (j.facts.github["https://api.github.com/repos/dream-num/univer/license"].spdx = "GPL-3.0"),
  },
  {
    id: "A42",
    title: "字体许可正文与登记不符",
    file: "registry-snapshot.json",
    expect: "字体候选 Noto Sans CJK SC 的许可正文未被识别为 SIL 开放字体许可 1.1",
    apply: (j) => (j.facts.license_texts["https://raw.githubusercontent.com/notofonts/noto-cjk/main/Sans/LICENSE"]["OFL-1.1"] = false),
  },
  {
    id: "A43",
    title: "注册表元数据缺少开源许可",
    file: "registry-snapshot.json",
    expect: "注册表元数据未给出可用的开源许可",
    apply: (j) => (j.facts.npm_latest["https://registry.npmjs.org/bits-ui/latest"].license = "SEE LICENSE IN LICENSE.md"),
  },
  {
    id: "A44",
    title: "官方资料结论的版本与快照不符",
    file: "references.json",
    expect: "第 16 节 §16#4 的结论未写明快照中的版本",
    apply: (j) => (j.rows.find((r) => r.clause === "§16#4").conclusion = "候选驱动内置的 SQLite 版本见数据层记录。"),
  },
  {
    id: "A45",
    title: "不可达地址未登记替代依据",
    file: "references.json",
    expect: "不可达且未登记替代依据",
    // 保留说明文字但删去替代来源登记，并把快照里该地址的探测结果改为失败。
    apply: (j, dir) => {
      const row = j.rows.find((r) => r.clause === "§16#6");
      delete row.substitutes["https://modelcontextprotocol.io/specification/latest/basic/authorization"];
      const p = path.join(dir, ARCH_DIR, "registry-snapshot.json");
      const snap = JSON.parse(fs.readFileSync(p, "utf8"));
      const probe = snap.facts.prd_urls.find((x) => x.url.includes("modelcontextprotocol.io"));
      if (!probe) throw new Error("用例前提：快照应有 MCP 规范站的探测记录");
      probe.ok = false;
      probe.status = 0;
      fs.writeFileSync(p, JSON.stringify(snap, null, 2) + "\n");
    },
  },
  {
    id: "A46",
    title: "分发依据缺少数据卷资料",
    file: "distribution.json",
    expect: "分发依据缺少 PRD 第 16 节所列地址或其登记的替代来源",
    apply: (j) => void j.sources.splice(j.sources.findIndex((s) => s.url.includes("/engine/storage/volumes.md")), 1),
  },
  {
    id: "A47",
    title: "启用特性不在注册表特性清单",
    file: "dependencies.json",
    expect: "依赖 reqwest：登记的启用特性不在注册表特性清单中：rustls-tls",
    apply: (j) => (j.find((e) => e.id === "reqwest").features.enable = ["rustls-tls", "stream"]),
  },
  {
    id: "A48",
    title: "关闭非空默认特性未写说明",
    file: "dependencies.json",
    expect: "依赖 rusqlite：关闭了非空默认特性，未写明特性说明",
    apply: (j) => void delete j.find((e) => e.id === "rusqlite").feature_note,
  },
];

function main() {
  const dir = makeIsolated();
  const out = [];
  let failed = 0;
  try {
    const baseline = runCheck(dir);
    out.push(`1..${CASES.length + 1}`);
    out.push("ok 1 - 原样副本通过架构与依赖核对");
    if (baseline.code !== 0) {
      failed++;
      out[out.length - 1] = "not ok 1 - 原样副本通过架构与依赖核对";
      out.push(`# 原样副本即失败：${JSON.stringify(baseline.problems ?? baseline.stderr).slice(0, 300)}`);
    }
    CASES.forEach((c, i) => {
      // A32、A45 同时改两个文件：逐个记录原样、改动并恢复。
      const files = ["A32", "A45"].includes(c.id) ? [c.file, "registry-snapshot.json"] : [c.file];
      const originals = files.map((name) => fs.readFileSync(path.join(dir, ARCH_DIR, name), "utf8"));
      let ok = true;
      const notes = [];
      try {
        const j = JSON.parse(originals[0]);
        c.apply(j, dir);
        fs.writeFileSync(path.join(dir, ARCH_DIR, c.file), JSON.stringify(j, null, 2) + "\n");
      } catch (e) {
        ok = false;
        notes.push(`# 制造偏差失败：${e.message}`);
      }
      const broken = ok ? runCheck(dir) : null;
      if (ok) {
        const hit = Array.isArray(broken.problems) && broken.problems.some((p) => p.includes(c.expect));
        if (broken.code === 0) {
          ok = false;
          notes.push("# 偏差未被识别：check 退出 0");
        } else if (!hit) {
          ok = false;
          notes.push(`# 未点名预期问题“${c.expect}”：${JSON.stringify(broken.problems ?? broken.stderr).slice(0, 300)}`);
        }
      }
      // 恢复原样后须重新通过。
      files.forEach((name, k) => fs.writeFileSync(path.join(dir, ARCH_DIR, name), originals[k]));
      const restored = runCheck(dir);
      if (restored.code !== 0) {
        ok = false;
        notes.push(`# 恢复后未通过：${JSON.stringify(restored.problems ?? restored.stderr).slice(0, 300)}`);
      }
      if (!ok) failed++;
      out.push(`${ok ? "ok" : "not ok"} ${i + 2} - ${c.id} ${c.title}${broken && broken.code !== null ? `（退出 ${broken.code}）` : ""}`);
      out.push(...notes);
    });
    out.push(`# cases=${CASES.length + 1} failed=${failed} source=${ARCH_DIR}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  process.stdout.write(out.join("\n") + "\n");
  return failed ? 1 : 0;
}

process.exit(main());
