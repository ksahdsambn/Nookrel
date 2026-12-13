#!/usr/bin/env node
// Nookrel 需求追踪表（T002）：每条 PRD 条款 → 实施编号、补验编号、反例、验收路径与证据。
//
//   node tools/nk-trace.mjs check            双向核对；零孤项、零冲突时退出 0
//   node tools/nk-trace.mjs uncovered        只列尚未追踪的 PRD 条款块
//   node tools/nk-trace.mjs render           由源文件生成 Nookrel-Traceability.md
//   node tools/nk-trace.mjs verify            从磁盘重读追踪表，与按当前源和台账重新生成的结果比对
//   node tools/nk-trace.mjs task T021        列出某任务关联的条款与 PRD 原文
//
// 源文件 tools/trace/requirements.txt 每行一条：
//   §节/小节 | 类型 | PRD 定位短语 | 实施 | 补验 | 反例 | 验收
// 类型取 能力、权限、角色、数值、挑战、例外、排除、交付、验收、描述。定位短语必须是该节
// PRD 原文的子串，据此解析到唯一的条款块。以 # 开头或空行为注释。
// 验收取 A01–A28、15.2-1 至 15.2-5、15.3。
//
// 语言与区域登记 tools/trace/i18n-surfaces.txt 分“表面、选择顺序、数据不变量”三节，每行：
//   条目 | 负责人 | §节/小节|PRD 定位短语 | 测试编号 | 预期
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { BASELINE, TRACE_FILE, EVIDENCE_DIR, root, lfNormalized, stamp, log } from "./nk-lib.mjs";
import { loadLedger, derive } from "./nk-ledger.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const SOURCE = path.join(HERE, "trace", "requirements.txt");
const SURFACES = path.join(HERE, "trace", "i18n-surfaces.txt");
const TYPES = ["能力", "权限", "角色", "数值", "挑战", "例外", "排除", "交付", "验收", "描述"];
const NORMATIVE = TYPES.filter((t) => t !== "描述");
const taskNo = (t) => Number(t.slice(1));
const taskOk = (t) => /^T\d{3}$/.test(t) && taskNo(t) >= 1 && taskNo(t) <= BASELINE.taskCount;
const ACCEPT = new Map([
  ...Array.from({ length: 28 }, (_, i) => [`A${String(i + 1).padStart(2, "0")}`, `T${String(161 + i)}`]),
  ...Array.from({ length: 5 }, (_, i) => [`15.2-${i + 1}`, `T${String(189 + i)}`]),
  ["15.3", "T194"],
]);
const acceptOk = (a) => ACCEPT.has(a) || a === "15.3";
const list = (cell) => (cell && cell !== "—" && cell !== "无" ? cell.split(/[，,]/).map((s) => s.trim()).filter(Boolean) : []);
const idOk = (re, ok) => re.every((x) => ok(x));

// 把 PRD 切成条款块：段落、列表项、编号项、表格行各为一块，按所在节与小节编号。
export function parsePrd(text) {
  const blocks = [];
  const lines = text.split("\n");
  let section = "00";
  let sub = null;
  let seq = 0;
  let para = [];
  const code = (h) => (h.match(/^(\d+(?:\.\d+)?)/) || [, null])[1];
  const push = (kind, t, n) => blocks.push({ id: `§${section}${sub ? "/" + sub : ""}#${n}`, section, sub, kind, text: t, n });
  const flush = () => {
    if (para.length) push("段落", para.join(""), ++seq);
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trimEnd();
    if (!line.trim()) {
      flush();
      continue;
    }
    if (line.startsWith("## ")) {
      flush();
      // 无编号的标题（如“目录”）不开启新节，也不重置块序号。
      const c = code(line.slice(3));
      if (c) {
        section = c;
        sub = null;
        seq = 0;
      }
      continue;
    }
    if (line.startsWith("### ")) {
      flush();
      sub = code(line.slice(4));
      seq = 0;
      continue;
    }
    if (/^---+$/.test(line.trim())) {
      flush();
      continue;
    }
    if (line.startsWith("|")) {
      flush();
      if (/^\|\s*-{3,}/.test(line)) continue;
      const isHeader = /^\|\s*-{3,}/.test((lines[i + 1] ?? "").trim());
      push(isHeader ? "表头" : "表格行", line, ++seq);
      continue;
    }
    if (/^- /.test(line)) {
      flush();
      push("列表项", line.slice(2), ++seq);
      continue;
    }
    if (/^\d+\. /.test(line)) {
      flush();
      push("编号项", line.replace(/^\d+\. /, ""), ++seq);
      continue;
    }
    para.push(line.trim());
  }
  flush();
  for (const b of blocks) {
    // 表头与目录不承载可验收要求。
    b.autoDescriptive = b.kind === "表头" || (b.section === "00" && /\]\(#/.test(b.text));
  }
  const dup = blocks.map((b) => b.id).filter((id, i, a) => a.indexOf(id) !== i);
  if (dup.length) throw new Error(`条款块编号重复：${[...new Set(dup)].join("、")}`);
  return blocks;
}

const refMatches = (b, ref) => {
  const pure = ref.replace(/^§/, "");
  const [sec, ssub] = pure.split("/");
  return b.section === sec && (ssub === undefined || b.sub === ssub);
};

function parseSource(raw) {
  const rows = [];
  raw.split("\n").forEach((line, idx) => {
    if (!line.trim() || line.startsWith("#")) return;
    let cells = line.split(" | ").map((s) => s.trim());
    // 定位短语是 PRD 原文，本身可能含“ | ”：多出的列并回短语。
    if (cells.length > 7) cells = [...cells.slice(0, 2), cells.slice(2, cells.length - 4).join(" | "), ...cells.slice(-4)];
    if (cells.length !== 7) throw new Error(`requirements.txt 第 ${idx + 1} 行应有 7 列，实际 ${cells.length}`);
    rows.push({ line: idx + 1, ref: cells[0], type: cells[1], phrase: cells[2], impl: list(cells[3]), reverify: list(cells[4]), negative: cells[5], accept: list(cells[6]), raw: cells });
  });
  return rows;
}

// 追踪表全量核对，返回结构化结果；check 与 render 共用。
export function evaluate(rootDir, sourceText = fs.existsSync(SOURCE) ? fs.readFileSync(SOURCE, "utf8") : "") {
  const prd = lfNormalized(path.join(rootDir, BASELINE.prd.file)).toString("utf8");
  const blocks = parsePrd(prd);
  const rows = parseSource(sourceText);
  const problems = [];
  const covered = new Map();
  const byBlockType = new Map();
  const seen = new Set();
  const refTasks = new Set();
  const refAccept = new Set();

  for (const r of rows) {
    if (!TYPES.includes(r.type)) problems.push(`E r${r.line} 未知类型 ${r.type}`);
    if (!/^§\d{2}(\/\d+\.\d+)?$/.test(r.ref)) problems.push(`E r${r.line} 节引用格式无效 ${r.ref}`);
    const hits = blocks.filter((b) => refMatches(b, r.ref) && b.text.includes(r.phrase));
    const distinct = [...new Set(hits.map((b) => b.id))];
    if (distinct.length === 0) {
      problems.push(`E r${r.line} 定位短语在 ${r.ref} 中不存在：${r.phrase}`);
      continue;
    }
    if (distinct.length > 1) {
      problems.push(`E r${r.line} 定位短语在 ${r.ref} 中不唯一（${distinct.join("、")}）：${r.phrase}`);
      continue;
    }
    const block = hits[0];
    r.block = block;
    const key = `${block.id}|${r.type}|${r.phrase}`;
    if (seen.has(key)) problems.push(`X r${r.line} 重复条目 ${key}`);
    seen.add(key);
    const nth = (covered.get(block.id) ?? 0) + 1;
    covered.set(block.id, nth);
    r.id = `R${block.id.slice(1)}${String.fromCharCode(96 + nth)}`;
    (byBlockType.get(block.id) ?? byBlockType.set(block.id, new Set()).get(block.id)).add(r.type);

    if (!idOk(r.impl, taskOk)) problems.push(`E r${r.line} 实施编号无效`);
    if (!idOk(r.reverify, taskOk)) problems.push(`E r${r.line} 补验编号无效`);
    if (r.accept.some((a) => !acceptOk(a))) problems.push(`E r${r.line} 验收路径无效 ${r.accept}`);
    r.impl.forEach((t) => refTasks.add(t));
    r.reverify.forEach((t) => refTasks.add(t));
    r.accept.forEach((a) => refAccept.add(a));

    if (r.type === "描述") {
      if (r.impl.length || r.reverify.length || r.accept.length) problems.push(`X r${r.line} 描述性行不应有实施、补验或验收`);
      if (!r.negative || r.negative === "—") problems.push(`X r${r.line} 描述性行须写明不构成可验收条款的理由`);
      continue;
    }
    if (!r.negative || r.negative === "—") problems.push(`X r${r.line} 缺少反例`);
    if (!r.accept.length) problems.push(`X r${r.line} 缺少验收路径`);
    if (r.type === "排除") {
      if (r.impl.length) problems.push(`X r${r.line} 排除项却有实施编号 ${r.impl}`);
      if (!r.reverify.length) problems.push(`X r${r.line} 排除项须有核验其不存在的补验编号`);
    } else if (!r.impl.length) {
      problems.push(`X r${r.line} 缺少实施编号`);
    }
    if (r.type === "数值" && !/\d/.test(r.phrase)) problems.push(`X r${r.line} 数值条款的定位短语须含数字`);
    // 补验是之后的复验点，不能早于首个实施编号。
    for (const t of r.reverify) {
      if (r.impl.length && taskOk(t) && taskOk(r.impl[0]) && taskNo(t) <= taskNo(r.impl[0])) {
        problems.push(`X r${r.line} 补验 ${t} 不晚于首个实施编号 ${r.impl[0]}`);
      }
    }
  }
  // 同一块既是排除又有实施类条款，即为冲突。
  for (const [id, types] of byBlockType) {
    if (types.has("排除") && [...types].some((t) => t !== "排除" && t !== "描述")) problems.push(`X ${id} 同时登记为排除项与实施条款`);
  }
  // 孤项一：没有任何追踪行的 PRD 条款块。
  const orphans = blocks.filter((b) => !b.autoDescriptive && !covered.has(b.id));
  for (const b of orphans) problems.push(`O 孤项条款 ${b.id}（${b.kind}）${b.text.slice(0, 46)}`);
  // 孤项二：未被任何行引用的任务。验收执行任务由验收路径隐含。
  const execTasks = new Set([...refAccept].map((a) => ACCEPT.get(a)));
  const unmapped = [];
  for (let n = 1; n <= BASELINE.taskCount; n++) {
    const t = `T${String(n).padStart(3, "0")}`;
    if (!refTasks.has(t) && !execTasks.has(t)) unmapped.push(t);
  }
  if (unmapped.length) problems.push(`O 未映射任务 ${unmapped.join("、")}`);
  // 孤项三：未被任何行引用的验收路径。
  const unreferencedAccept = [...ACCEPT.keys()].filter((a) => a !== "15.3" || true).filter((a) => !refAccept.has(a));
  if (unreferencedAccept.length) problems.push(`O 未被引用的验收路径 ${unreferencedAccept.join("、")}`);

  const normative = rows.filter((r) => r.type !== "描述" && r.block);
  // 指定核对按条款块原文定位：优先取定位短语本身含该原文的行，否则取该块首行。
  const find = (ref, phrase) =>
    rows.find((r) => r.ref === ref && r.block && r.block.text.includes(phrase) && r.phrase.includes(phrase)) ??
    rows.find((r) => r.ref === ref && r.block && r.block.text.includes(phrase));
  // 指定核对：四导航、两类表格、双部署双架构、单进程限制与全部性能指标。
  const named = [];
  for (const nav of ["项目", "进展", "动态", "我自己"]) {
    const r = find(`§02/2.1`, `| ${nav} |`);
    if (!r || !r.impl.includes("T031")) named.push(`四导航之“${nav}”未关联 T031`);
  }
  // 每条追踪行首个列出的实施编号即该要求的实施归属，须落在对应任务区间：
  // 结构化表 T059–T080（7.5 与 AI 填充列为 T124–T126），工作簿与导入导出 T081–T102。
  // 逐行核对；排除项没有实施编号，不在此列。
  const firstImpl = (r) => (r.impl.length && r.type !== "排除" ? taskNo(r.impl[0]) : null);
  const inRange = (n, lo, hi) => n !== null && n >= lo && n <= hi;
  const aiTable = (b) => b.sub === "7.5" || b.text.startsWith("| AI 填充 |");
  for (const r of normative) {
    const b = r.block;
    if (!b || b.autoDescriptive) continue;
    const n = firstImpl(r);
    if (b.section === "07" && n !== null) {
      if (!inRange(n, 59, 80) && !inRange(n, 124, 126)) named.push(`结构化数据表条款的首个实施编号不在 T059–T080 或 T124–T126：${b.text.slice(0, 30)}`);
      else if (aiTable(b) ? !inRange(n, 124, 126) : !inRange(n, 59, 80)) named.push(`结构化数据表条款归类不符（AI 建表与填充应在 T124–T126，其余在 T059–T080）：${b.text.slice(0, 30)}`);
    } else if (b.section === "08" && n !== null && !inRange(n, 81, 102)) {
      named.push(`工作簿与导入导出条款的首个实施编号不在 T081–T102：${b.text.slice(0, 30)}`);
    }
  }
  for (const [ref, phrase] of [
    ["§00", "各支持 AMD64、ARM64"],
    ["§13/13.3", "| Linux VPS |"],
    ["§13/13.3", "| Docker |"],
    ["§13/13.3", "| 通用 |"],
  ]) {
    const r = find(ref, phrase);
    if (!r || !r.impl.includes("T008") || !r.reverify.some((t) => t === "T158" || t === "T195") || !r.accept.includes("A22")) {
      named.push(`双部署双架构条款未完整关联（${ref} ${phrase}）：须 T008 实施、T158 或 T195 复验、A22 验收`);
    }
  }
  for (const [ref, phrase] of [
    ["§13/13.1", "运行一个常驻应用进程"],
    ["§13/13.2", "拒绝无限线程、队列、日志、缓存和全量加载"],
    ["§14/14.2", "| 运行形态 |"],
  ]) {
    const r = find(ref, phrase);
    if (!r || !r.impl.some((t) => ["T008", "T013", "T155"].includes(t))) named.push(`单进程限制条款未关联（${ref}）`);
  }
  const perf = blocks.filter((b) => b.section === "14" && b.sub === "14.2" && b.kind === "表格行");
  for (const b of perf) {
    const r = rows.find((x) => x.block === b && ["数值", "挑战"].includes(x.type));
    if (!r || !r.accept.includes("A22") || ![...r.impl, ...r.reverify].some((t) => ["T154", "T155", "T156", "T157", "T182"].includes(t))) {
      named.push(`性能指标未完整关联 A22 与实测任务：${b.text.slice(0, 30)}`);
    }
  }
  for (const phrase of ["两种部署在单核、1 GiB 内存", "另做单核 512 MiB 主机", "三十身份并发场景独立于五人日常内存场景", "密码哈希、复杂工作簿、PDF、备份和模型流另列峰值"]) {
    const r = rows.find((x) => x.block && x.block.section === "14" && x.phrase.includes(phrase) && ["数值", "挑战"].includes(x.type));
    if (!r || !r.accept.includes("A22")) named.push(`14.2 负载与挑战条件未按数值或挑战登记并关联 A22：${phrase}`);
  }
  problems.push(...named.map((p) => `N ${p}`));

  const typeCount = Object.fromEntries(TYPES.map((t) => [t, rows.filter((r) => r.type === t).length]));
  return {
    ok: problems.length === 0,
    problems,
    blocks,
    rows,
    covered,
    normative: normative.length,
    descriptiveBlocks: blocks.filter((b) => b.autoDescriptive).length + rows.filter((r) => r.type === "描述").length,
    typeCount,
    sectionCount: new Set(blocks.map((b) => b.section)).size,
  };
}

function taskStatus(rootDir) {
  const l = loadLedger(rootDir);
  return l.exists && !l.problems.length ? derive(l.records) : {};
}

function evidenceCell(r, status) {
  const cells = [...r.impl, ...r.reverify].map((t) => {
    const s = status[t];
    if (!s || s.status === "未开始") return `${t}:未开始`;
    return s.status === "通过" ? `${t}:通过@${s.attempt}` : `${t}:${s.status}@${s.attempt}`;
  });
  return cells.join("，") || "—";
}

const esc = (s) => String(s).replace(/\|/g, "\\|").replace(/\n/g, " ");

// PRD 2.3 要求覆盖的表面、三个登记小节；缺任一项即核对失败。
const REQUIRED_SURFACES = [
  "页面", "编辑器控件", "模板", "校验", "错误", "空态", "快捷键说明", "无障碍标签", "通知", "邮件", "审批",
  "自动化", "运行状态", "导入导出报告", "AI 操作", "MCP 工具说明", "REST 与 MCP 可读信息", "下载报告",
  "无交互作业", "第三方编辑器", "辅助技术",
];
const SURFACE_SECTIONS = ["表面", "选择顺序", "数据不变量"];

function renderSurfaces(rootDir, problems) {
  if (!fs.existsSync(SURFACES)) {
    problems.push("N 缺少 tools/trace/i18n-surfaces.txt（PRD 2.3 表面登记）");
    return { md: "", count: 0, sections: {} };
  }
  const prd = lfNormalized(path.join(rootDir, BASELINE.prd.file)).toString("utf8");
  const blocks = parsePrd(prd);
  const out = [];
  let heading = null;
  let count = 0;
  const sections = {};
  const names = new Set();
  for (const raw of fs.readFileSync(SURFACES, "utf8").split("\n")) {
    // 小节标题以“## ”开头，须先于“# 注释行”判断。
    if (raw.startsWith("## ")) {
      heading = raw.slice(3).trim();
      if (!SURFACE_SECTIONS.includes(heading)) problems.push(`N i18n-surfaces.txt 含未知小节：${heading}`);
      out.push(`### ${heading}`, "", "| 条目 | 负责人 | 依据 | 测试编号 | 预期 |", "| --- | --- | --- | --- | --- |");
      continue;
    }
    if (!raw.trim() || raw.startsWith("#")) continue;
    const cells = raw.split(" | ").map((s) => s.trim());
    if (cells.length !== 5) {
      problems.push(`N i18n-surfaces.txt 行列数不为 5：${raw.slice(0, 30)}`);
      continue;
    }
    const [name, owner, basis, tests, expected] = cells;
    const tasks = list(tests);
    if (!name || !owner || !expected || !tasks.length || !idOk(tasks, taskOk)) {
      problems.push(`N 2.3 登记行缺少负责人、测试编号或预期：${name}`);
    }
    const [ref, phrase] = basis.split("|");
    const hit = phrase ? blocks.find((b) => refMatches(b, ref) && b.text.includes(phrase)) : null;
    if (phrase && !hit) problems.push(`N 2.3 登记行的依据在 PRD 中不存在：${basis}`);
    if (heading === "表面" && name) names.add(name);
    sections[heading] = (sections[heading] ?? 0) + 1;
    count++;
    out.push(`| ${esc(name)} | ${esc(owner)} | ${hit ? `${hit.id}「${esc(phrase)}」` : esc(basis)} | ${tasks.join("、")} | ${esc(expected)} |`);
  }
  if (!out.length) problems.push("N 2.3 登记为空");
  for (const s of SURFACE_SECTIONS) if (!sections[s]) problems.push(`N 2.3 登记缺少“${s}”一节或为空`);
  const missing = REQUIRED_SURFACES.filter((s) => !names.has(s));
  if (missing.length) problems.push(`N 2.3 表面登记缺少：${missing.join("、")}`);
  return { md: out.join("\n"), count, sections };
}

function render(rootDir) {
  const problems = [];
  const ev = evaluate(rootDir);
  problems.push(...ev.problems);
  const surfaces = renderSurfaces(rootDir, problems);
  const status = taskStatus(rootDir);
  const t = stamp();
  const out = [];
  out.push("# Nookrel 需求追踪表", "");
  out.push(
    `基线 ${BASELINE.date}（PRD SHA-256 \`${BASELINE.prd.declared}\`）。本文件由 \`node tools/nk-trace.mjs render\` 生成，请勿手工修改；` +
      `源为 tools/trace/requirements.txt 与 tools/trace/i18n-surfaces.txt。生成于 ${t.local}。`,
    "",
  );
  out.push("## 1. 双向核对结果", "", "| 指标 | 数值 |", "| --- | --- |");
  out.push(`| PRD 条款块 | ${ev.blocks.length} |`);
  out.push(`| 已追踪条款 | ${ev.covered.size} |`);
  out.push(`| 追踪行（不含描述） | ${ev.normative} |`);
  out.push(`| 类型分布 | ${TYPES.map((k) => `${k} ${ev.typeCount[k]}`).join("，")} |`);
  const indexed = new Set(ev.rows.flatMap((x) => [...x.impl, ...x.reverify])).size;
  out.push(`| 作为实施或补验被索引的任务 | ${indexed} / ${BASELINE.taskCount} |`);
  out.push(
    `| 语言与区域登记行 | ${surfaces.count}（${SURFACE_SECTIONS.map((s) => `${s} ${surfaces.sections[s] ?? 0}`).join("，")}） |`,
  );
  out.push(`| 孤项（条款、任务、验收路径） | ${ev.problems.filter((p) => p.startsWith("O ")).length} |`);
  out.push(`| 冲突与无效登记 | ${ev.problems.filter((p) => p.startsWith("X ") || p.startsWith("E ")).length} |`);
  out.push(`| 指定核对未通过 | ${ev.problems.filter((p) => p.startsWith("N ")).length} |`);
  out.push(`| 结论 | ${problems.length === 0 ? "零孤项、零冲突" : "存在未决问题，见 check 输出"} |`, "");
  out.push("指定核对：四导航各自关联 T031；结构化数据表的首个实施编号落在 T059–T080（7.5 与 AI 填充列为 T124–T126），工作簿落在 T081–T102；双部署双架构由 T008 实施并在 T158 或 T195 复验、A22 验收；", "");
  out.push("单进程限制关联 T008、T013 或 T155；14.2 两张表的每一行与四段负载说明均按数值或挑战登记并关联 A22 与 T154–T157、T182。", "");
  out.push("证据列由台账的最新有效状态生成：通过@尝试号，或当前状态。", "");
  out.push("## 2. 语言与区域登记（PRD 2.3）", "");
  out.push(surfaces.md || "（缺少 tools/trace/i18n-surfaces.txt）");
  out.push("");
  out.push("## 3. 追溯明细（按 PRD 节）", "");
  let lastSec = null;
  let lastSub = null;
  for (const r of ev.rows) {
    if (!r.block) continue;
    const sec = r.block.section === "00" ? "00 前言" : r.block.section;
    if (sec !== lastSec) {
      out.push(`### §${sec}`, "");
      lastSec = sec;
      lastSub = null;
    }
    if (r.block.sub && r.block.sub !== lastSub) {
      out.push(`#### §${r.block.section}/${r.block.sub}`, "", "| 编号 | 类型 | PRD 条款（定位短语） | 实施 | 补验 | 反例 | 验收 | 证据 |", "| --- | --- | --- | --- | --- | --- | --- | --- |");
      lastSub = r.block.sub;
    } else if (!r.block.sub && lastSub !== "§") {
      out.push("| 编号 | 类型 | PRD 条款（定位短语） | 实施 | 补验 | 反例 | 验收 | 证据 |", "| --- | --- | --- | --- | --- | --- | --- | --- |");
      lastSub = "§";
    }
    out.push(
      `| ${r.id} | ${r.type} | ${r.block.id}「${esc(r.phrase)}」 | ${r.impl.join("、") || "无"} | ${r.reverify.join("、") || "—"} | ${esc(r.negative)} | ${r.accept.join("、") || "—"} | ${r.type === "描述" ? "—" : evidenceCell(r, status)} |`,
    );
  }
  out.push("", "## 4. 按实施编号索引", "", "| 任务 | 作为实施的条款 | 作为补验的条款 |", "| --- | --- | --- |");
  for (let n = 1; n <= BASELINE.taskCount; n++) {
    const t = `T${String(n).padStart(3, "0")}`;
    const a = ev.rows.filter((r) => r.impl.includes(t)).map((r) => r.id);
    const b = ev.rows.filter((r) => r.reverify.includes(t)).map((r) => r.id);
    const acc = [...ACCEPT].filter(([, task]) => task === t).map(([k]) => k);
    out.push(`| ${t} | ${a.join("、") || "—"} | ${b.join("、") || "—"}${acc.length ? `（执行验收 ${acc.join("、")}）` : ""} |`);
  }
  out.push("");
  return {
    text: out.join("\n"),
    problems,
    blocks: ev.blocks.length,
    covered: ev.covered.size,
    normative: ev.normative,
    indexed,
    surfaces,
  };
}

function main() {
  const [cmd, arg] = process.argv.slice(2);
  const rootDir = root();
  if (cmd === "check") {
    const problems = [];
    const ev = evaluate(rootDir);
    problems.push(...ev.problems);
    const surfaces = renderSurfaces(rootDir, problems);
    const indexed = new Set(ev.rows.flatMap((x) => [...x.impl, ...x.reverify])).size;
    log({
      ok: problems.length === 0,
      problems,
      blocks: ev.blocks.length,
      covered: ev.covered.size,
      normative: ev.normative,
      rows: ev.rows.length,
      tasks_indexed: indexed,
      typeCount: ev.typeCount,
      locale_rows: surfaces.count,
      locale_sections: surfaces.sections,
    });
    return problems.length ? 1 : 0;
  }
  if (cmd === "uncovered") {
    const ev = evaluate(rootDir);
    for (const b of ev.blocks.filter((x) => !x.autoDescriptive && !ev.covered.has(x.id))) process.stdout.write(`${b.id}（${b.kind}）${b.text}\n`);
    process.stdout.write(`uncovered=${ev.blocks.filter((x) => !x.autoDescriptive && !ev.covered.has(x.id)).length}\n`);
    return 0;
  }
  if (cmd === "render") {
    const r = render(rootDir);
    fs.writeFileSync(path.join(rootDir, TRACE_FILE), r.text);
    log({ ok: r.problems.length === 0, file: TRACE_FILE, bytes: Buffer.byteLength(r.text), problems: r.problems });
    return r.problems.length ? 1 : 0;
  }
  // 从磁盘重读追踪表，与按当前源文件和台账重新生成的结果逐行比对（生成时间一行除外）。
  if (cmd === "verify") {
    const file = path.join(rootDir, TRACE_FILE);
    if (!fs.existsSync(file)) {
      log({ ok: false, file: TRACE_FILE, reason: "TRACE_FILE_MISSING" });
      return 1;
    }
    const r = render(rootDir);
    // 重新生成时忽略生成时间一行；其余内容须与磁盘文件逐行一致。
    const strip = (s) => s.split("\n").map((l) => l.replace(/生成于 \S+。/, "生成于 <时间>。")).join("\n");
    const disk = fs.readFileSync(file, "utf8");
    const diskLines = strip(disk).split("\n");
    const freshLines = strip(r.text).split("\n");
    const firstDiff = diskLines.findIndex((l, i) => l !== freshLines[i]);
    const same = firstDiff < 0 && diskLines.length === freshLines.length;
    log({
      ok: same && r.problems.length === 0,
      file: TRACE_FILE,
      bytes: Buffer.byteLength(disk),
      lines: diskLines.length,
      matches_source_and_ledger: same,
      first_diff_line: same ? null : firstDiff + 1,
      blocks: r.blocks,
      covered: r.covered,
      normative_rows: r.normative,
      tasks_indexed: r.indexed,
      orphans: r.problems.filter((p) => p.startsWith("O ")).length,
      conflicts: r.problems.filter((p) => p.startsWith("X ") || p.startsWith("E ")).length,
      named_failures: r.problems.filter((p) => p.startsWith("N ")).length,
      locale_rows: r.surfaces.count,
      problems: r.problems,
    });
    return same && r.problems.length === 0 ? 0 : 1;
  }
  if (cmd === "task" && taskOk(arg ?? "")) {
    const ev = evaluate(rootDir);
    const rows = ev.rows.filter((r) => r.block && (r.impl.includes(arg) || r.reverify.includes(arg)));
    for (const r of rows) {
      process.stdout.write(`${r.id} | ${r.type} | ${r.block.id} | 实施 ${r.impl.join("、") || "无"} | 补验 ${r.reverify.join("、") || "—"} | 验收 ${r.accept.join("、") || "—"}\n  PRD：${r.block.text}\n  反例：${r.negative}\n`);
    }
    process.stdout.write(`task=${arg} rows=${rows.length} problems=${ev.problems.length}\n`);
    return 0;
  }
  process.stdout.write("usage: node tools/nk-trace.mjs <check|uncovered|render|verify|task T021>\n");
  return 2;
}

if (path.resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) {
  process.exit(main());
}
