// T003 架构与依赖决策的公共库：决策源文件定位与读取、PRD 13.1 表与 13.2 第 5 条的结构化读取。
// 供 tools/nk-arch.mjs、tools/nk-arch-fetch.mjs 及其测试使用；零依赖，Node 22+。
import fs from "node:fs";
import path from "node:path";
import { BASELINE, lfNormalized } from "./nk-lib.mjs";
import { parsePrd, evaluate as traceEvaluate } from "./nk-trace.mjs";

export const ARCH_DIR = "app/docs/architecture";
export const SNAPSHOT_FILE = "registry-snapshot.json";
export const RENDERED_FILE = "T003-架构与依赖决策.md";
export const DECISION_FILES = [
  "layers.json",
  "boundaries.json",
  "dependencies.json",
  "licensing.json",
  "distribution.json",
  "sqlite.json",
  "mcp.json",
  "i18n.json",
  "glossary.json",
  "references.json",
];
export const TASK_RE = /^T(0\d\d|[1-8]\d\d|9[0-8]\d|19[0-5])$/;
export const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;
export const KINDS = ["crate", "npm", "toolchain", "self-built", "platform", "vendored"];
export const SCOPES_ALLOWED = ["runtime", "build", "dev"];
export const DECISIONS = ["fixed", "candidate", "auxiliary"];
export const SNAPSHOT_SCHEMA = "nookrel-registry-snapshot/1";
export const BLOCK_ID_RE = /^§\d{2}(\/\d+\.\d+)?#\d+[a-z]?$/;
export const NOON = (id) => Number(id.slice(1));

export const archRoot = (rootDir) => path.join(rootDir, ARCH_DIR);

export function readJsonFile(file) {
  try {
    return { ok: true, data: JSON.parse(fs.readFileSync(file, "utf8")) };
  } catch (e) {
    return { ok: false, code: e.code === "ENOENT" ? "MISSING" : "INVALID", error: String(e.message).slice(0, 160), file };
  }
}

// 读全部决策源；缺失或无法解析的文件记为问题，不中断其余核对。
export function loadDecisions(rootDir) {
  const out = { problems: [], dir: archRoot(rootDir) };
  for (const name of DECISION_FILES) {
    const r = readJsonFile(path.join(rootDir, ARCH_DIR, name));
    if (!r.ok) out.problems.push(`决策源缺失或无法解析：${name}（${r.code}）`);
    out[name.replace(".json", "")] = r.ok ? r.data : null;
  }
  const snap = readJsonFile(path.join(rootDir, ARCH_DIR, SNAPSHOT_FILE));
  if (!snap.ok) out.problems.push(`注册表快照缺失或无法解析：${SNAPSHOT_FILE}（${snap.code}）`);
  out.snapshot = snap.ok ? snap.data : null;
  return out;
}

export const isTask = (id) => typeof id === "string" && TASK_RE.test(id) && NOON(id) >= 1 && NOON(id) <= BASELINE.taskCount;

// PRD 第 13 节与第 16 节的条款块，以及 13.1 表格行的拆分结果。
export function prdFacts(rootDir) {
  const text = lfNormalized(path.join(rootDir, BASELINE.prd.file)).toString("utf8");
  const blocks = parsePrd(text);
  const inSec = (sec, sub) => blocks.filter((b) => b.section === sec && (sub === undefined || b.sub === sub));
  const rows = inSec("13", "13.1")
    .filter((b) => b.kind === "表格行" && !b.autoDescriptive)
    .map((b) => {
      const cells = b.text.replace(/^\|/, "").replace(/\|$/, "").split(" | ").map((s) => s.trim());
      return { id: b.id, name: cells[0], selection: cells[1], boundary: cells[2], tokens: cells[1].split("、").map((s) => s.trim()) };
    });
  const clause = (sec, sub, phrase) => {
    const hit = inSec(sec, sub).find((b) => !b.autoDescriptive && b.text.includes(phrase));
    return hit ? { id: hit.id, text: hit.text } : null;
  };
  // 13.2 第 5 条：两句列出的常驻依赖类别。
  const resource = clause("13", "13.2", "资源隔离");
  const categories = [];
  if (resource) {
    const a = /无需(.+?)。/.exec(resource.text);
    const b = /生产不引入常驻(.+?)。/.exec(resource.text);
    if (a) categories.push(...a[1].split(/[、或]/).map((s) => s.trim()));
    if (b) categories.push(...b[1].split(/[、或]/).map((s) => s.trim().replace(/^额外\s*/, "")));
  }
  const stackIntro = clause("13", "13.1", "采用模块化单体");
  const refs = inSec("16")
    .filter((b) => b.kind === "表格行" && !b.autoDescriptive)
    .map((b) => {
      const cells = b.text.replace(/^\|/, "").replace(/\|$/, "").split(" | ").map((s) => s.trim());
      const urls = [...cells[0].matchAll(/\]\((https?:\/\/[^)]+)\)/g)].map((m) => m[1]);
      return { id: b.id, sources: cells[0], urls, check: cells[1] };
    });
  const allText13 = inSec("13")
    .filter((b) => !b.autoDescriptive)
    .map((b) => b.text)
    .join("\n");
  const allText16 = inSec("16")
    .filter((b) => !b.autoDescriptive)
    .map((b) => b.text)
    .join("\n");
  const nav = inSec("02", "2.1")
    .filter((b) => b.kind === "表格行" && !b.autoDescriptive)
    .map((b) => b.text.replace(/^\|/, "").split(" | ")[0].trim());
  const ids = new Set(blocks.map((b) => b.id));
  const textOf = (id) => blocks.find((b) => b.id === id)?.text ?? null;
  const text23 = inSec("02", "2.3")
    .filter((b) => !b.autoDescriptive)
    .map((b) => b.text)
    .join("\n");
  return { blocks, rows, categories, stackIntro, refs, nav, ids, textOf, text23, allText13, allText16 };
}

export const httpsUrl = (u) => typeof u === "string" && /^https:\/\/[^\s|]+$/.test(u);

// 校验来源条目：地址、查阅日期，且在快照中有成功抓取记录。
export function sourceProblems(source, label, snapshot) {
  const problems = [];
  if (!source || typeof source !== "object") return [`${label}：缺少来源`];
  if (!httpsUrl(source.url)) problems.push(`${label}：来源地址无效`);
  if (!DATE_RE.test(source.accessed ?? "")) problems.push(`${label}：缺少查阅日期`);
  if (snapshot && snapshot.sources) {
    const hit = snapshot.sources.find((s) => s.url === source.url);
    if (!hit) problems.push(`${label}：来源未在快照中抓取`);
    else if (!hit.ok) problems.push(`${label}：来源抓取失败`);
  }
  return problems;
}

const versionTuple = (v) => String(v).split(".").map(Number);
// 版本先后比较：逐段比较，缺段按 0 计；相等时视为“不低于”。
export function atLeast(a, b) {
  const x = versionTuple(a);
  const y = versionTuple(b);
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const p = x[i] ?? 0;
    const q = y[i] ?? 0;
    if (p !== q) return p > q;
  }
  return true;
}

// SPDX 许可表达式里的许可标识与例外标识（忽略 AND、OR 与括号）。
export function spdxIdentifiers(expr) {
  const tokens = String(expr ?? "")
    .replace(/\(/g, " ( ")
    .replace(/\)/g, " ) ")
    .split(/\s+/)
    .filter(Boolean);
  const out = [];
  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i];
    if (t === "AND" || t === "OR" || t === "(" || t === ")") continue;
    if (t === "WITH") {
      const e = tokens[i + 1];
      if (e && e !== "AND" && e !== "OR") out.push(e);
      i += 1;
      continue;
    }
    out.push(t);
  }
  return out;
}

const tryRegExp = (source) => {
  try {
    return typeof source === "string" && source.length ? new RegExp(source) : null;
  } catch {
    return null;
  }
};

export function evaluate(rootDir) {
  const problems = [];
  const P = (m) => problems.push(m);
  const d = loadDecisions(rootDir);
  const counts = {};
  if (d.problems.length) return { problems: d.problems, counts, d, landing: [] };
  const f = prdFacts(rootDir);
  const snap = d.snapshot;
  const src = (source, label) => {
    for (const p of sourceProblems(source, label, snap)) P(p);
  };
  const nonEmpty = (v) => Array.isArray(v) && v.length > 0 && v.every((x) => typeof x === "string" && x.trim());
  // 验证编号：非空且全部有效；返回其中有效的编号。
  const tasks = (ids, label) => {
    if (!nonEmpty(ids)) P(`${label}：缺少验证编号`);
    else for (const t of ids) if (!isTask(t)) P(`${label}：验证编号无效 ${String(t)}`);
    return Array.isArray(ids) ? ids.filter(isTask) : [];
  };
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

  // ── 一、领域决策逐条比对 ──
  const layers = Array.isArray(d.layers?.layers) ? d.layers.layers : [];
  counts.layers = layers.length;
  if (layers.length !== f.rows.length) P(`领域数量不符：登记 ${layers.length}，PRD ${f.rows.length}`);
  const layerNames = new Set();
  for (const l of layers) {
    if (layerNames.has(l.name)) P(`领域重复：${l.name}`);
    layerNames.add(l.name);
    if (!f.rows.some((r) => r.name === l.name)) P(`PRD 未列出的领域：${l.name}`);
  }
  for (const row of f.rows) {
    const hit = layers.find((l) => l.name === row.name);
    if (!hit) {
      P(`缺少领域：${row.name}`);
      continue;
    }
    const label = `领域 ${row.name}`;
    if (hit.selection !== row.selection) P(`${label} 的选型与 PRD 原文不一致`);
    if (hit.boundary !== row.boundary) P(`${label} 的职责边界与 PRD 原文不一致`);
    if (hit.prd_clause !== row.id) P(`${label} 的条款编号应为 ${row.id}`);
    if (hit.fixed !== true) P(`第 13 节固定的领域被标为候选：${row.name}`);
    if (!Array.isArray(hit.basis) || !hit.basis.length) P(`${label}：缺少依据`);
    else for (const s of hit.basis) {
      if (!s?.title) P(`${label} 的依据缺少标题`);
      src(s, `${label} 的依据`);
    }
    if (!nonEmpty(hit.limits)) P(`${label}：缺少限制`);
    if (!Array.isArray(hit.alternatives) || !hit.alternatives.length) P(`${label}：缺少替代候选`);
    else for (const alt of hit.alternatives) {
      if (!alt?.name || !alt?.status || !alt?.reason) P(`${label} 的替代候选缺项`);
      if (!["已排除", "候选"].includes(alt?.status)) P(`${label} 的替代候选 ${alt?.name} 状态无效`);
      if (alt?.status === "候选" && !nonEmpty(hit.measure)) P(`${label} 的候选 ${alt.name} 缺少实测编号`);
    }
    // 实测编号只在给出时校验有效性；有候选替代时必须给出（上面已核对）。
    const measured = [].concat(hit.measure ?? []).filter(Boolean);
    if (measured.length) tasks(measured, `${label} 的实测`);
    tasks(hit.verify, label);
  }
  if (typeof d.layers?.principle !== "string" || !d.layers.principle.includes("按同负载实测") || !d.layers.principle.includes("未实测前不标为已确定")) P("架构原则须写明候选组件按同负载实测择优、未实测前不标为已确定");

  // ── 二、单体边界与常驻依赖拒绝 ──
  const requiredRules = {
    resident_process: 1,
    listen_port: 1,
    main_database: 1,
    data_dir: 1,
    embedded_web: true,
    same_artifact: true,
    build_tools_isolated: true,
    internal_direct_calls: true,
    orm: false,
    network_filesystem: false,
  };
  const rules = Array.isArray(d.boundaries?.rules) ? d.boundaries.rules : [];
  counts.boundary_rules = rules.length;
  for (const [id, value] of Object.entries(requiredRules)) {
    const hits = rules.filter((r) => r.id === id);
    if (hits.length !== 1) {
      P(`单体边界规则 ${id} 应恰有一条，实为 ${hits.length}`);
      continue;
    }
    if (hits[0].value !== value) P(`单体边界规则 ${id} 的取值应为 ${String(value)}`);
    if (typeof hits[0].quote !== "string" || !f.allText13.includes(hits[0].quote)) P(`单体边界规则 ${id} 缺少 PRD 原文引用`);
    if (!hits[0].text) P(`单体边界规则 ${id} 缺少说明`);
  }
  for (const r of rules) if (!(r.id in requiredRules)) P(`未规定的边界规则：${r.id}`);
  const reject = Array.isArray(d.boundaries?.resident_reject) ? d.boundaries.resident_reject : [];
  counts.resident_reject = reject.length;
  const rejectCats = new Set(reject.map((r) => r.category));
  for (const c of f.categories) if (!rejectCats.has(c)) P(`常驻依赖禁止清单缺少：${c}`);
  for (const r of reject) {
    if (!f.categories.includes(r.category)) P(`PRD 未列出的常驻依赖类别：${r.category}`);
    if (!nonEmpty(r.examples)) P(`常驻依赖 ${r.category}：缺少示例`);
    tasks(r.verify, `常驻依赖 ${r.category}`);
  }
  if (d.boundaries?.feature_policy?.default_features !== false) P("特性策略应为关闭默认特性");
  if (d.boundaries?.feature_policy?.runtime_scope_only !== true) P("特性策略应为只对运行时依赖启用所需特性");

  // ── 三、依赖候选逐条登记 ──
  const deps = Array.isArray(d.dependencies) ? d.dependencies : [];
  counts.deps = deps.length;
  counts.runtime_deps = deps.filter((e) => e?.scope === "runtime").length;
  counts.candidates = deps.filter((e) => e?.decision === "candidate").length;
  const depIds = new Set();
  const forbiddenExamples = new Map();
  for (const r of reject) for (const e of r.examples ?? []) forbiddenExamples.set(String(e).toLowerCase(), r.category);
  const prdText = f.allText13 + "\n" + f.allText16;
  for (const e of deps) {
    const label = `依赖 ${e.id ?? "?"}`;
    if (depIds.has(e.id)) P(`依赖标识重复：${e.id}`);
    depIds.add(e.id);
    if (!KINDS.includes(e.kind)) P(`${label}：类别无效`);
    if (!SCOPES_ALLOWED.includes(e.scope)) P(`${label}：作用域无效`);
    if (!DECISIONS.includes(e.decision)) P(`${label}：决策无效`);
    if (!layerNames.has(e.layer)) P(`${label}：领域不存在`);
    if (e.registry !== null && !["crates", "npm"].includes(e.registry)) P(`${label}：注册表无效`);
    if (e.registry && (typeof e.name !== "string" || !e.name)) P(`${label}：缺少注册表名称`);
    if (!nonEmpty(e.prd)) P(`${label}：缺少 PRD 选型片段`);
    else {
      for (const t of e.prd) {
        if (prdText.includes(t)) continue;
        const served = deps.find((x) => x?.id === e.serves);
        const servedNamed = Array.isArray(served?.prd) && served.prd.some((pt) => prdText.includes(pt));
        if (e.scope === "runtime") P(`PRD 未提及的运行时依赖：${e.id}（${t}）`);
        else if (!servedNamed) P(`${label}：PRD 未提及且未登记所服务的选型组件`);
      }
    }
    if (!e.role) P(`${label}：缺少职责`);
    if (!nonEmpty(e.limits)) P(`${label}：缺少限制`);
    if (!Array.isArray(e.alternatives)) P(`${label}：缺少替代候选`);
    tasks(e.verify, label);
    if (e.decision === "candidate") {
      if (!nonEmpty(e.measure)) P(`${label}：候选组件缺少同负载实测编号`);
      else tasks(e.measure, `${label} 的实测`);
      if (e.resolved) P(`${label}：候选组件未实测即标为已确定`);
    }
    if (e.serves !== undefined && !deps.some((x) => x?.id === e.serves)) P(`${label}：所服务的依赖不存在`);
    if (e.registry === "crates" && e.scope === "runtime") {
      if (e.features?.default !== false) P(`${label}：运行时 crate 未关闭默认特性`);
      const enable = Array.isArray(e.features?.enable) ? e.features.enable : null;
      if (!enable) P(`${label}：未登记启用特性`);
      else {
        // 启用的特性须存在于注册表特性清单（含展开项里出现的隐式特性）；关掉非空默认特性须写明说明。
        const p = (snap?.packages ?? []).find((x) => x.ok && x.registry === "crates" && x.name === e.name);
        const map = p && p.features && !Array.isArray(p.features) ? p.features : {};
        const items = new Set(Object.values(map).flat().map((x) => String(x).split("/")[0].replace(/^dep:/, "")));
        for (const name of enable) if (!(name in map) && !items.has(name)) P(`${label}：登记的启用特性不在注册表特性清单中：${name}`);
        if ((p?.default_features ?? []).length && !(typeof e.feature_note === "string" && e.feature_note.trim())) P(`${label}：关闭了非空默认特性，未写明特性说明`);
      }
    }
    const lower = String(e.name ?? e.id ?? "").toLowerCase();
    if (forbiddenExamples.has(lower)) P(`登记了常驻依赖：${e.name ?? e.id}（${forbiddenExamples.get(lower)}）`);
    if (e.resident === true) P(`登记了常驻依赖：${e.id}`);
  }
  for (const row of f.rows) for (const t of row.tokens) if (!deps.some((e) => Array.isArray(e?.prd) && e.prd.includes(t))) P(`选型列的组件未登记：${t}`);

  // ── 四、注册表快照取证 ──
  const fx = snap?.facts ?? {};
  if (snap) {
    if (snap.schema !== SNAPSHOT_SCHEMA) P("快照格式不符");
    if (!(Date.parse(snap.fetched_at_utc) > 0) || !DATE_RE.test(snap.fetched_on ?? "")) P("快照缺少抓取时间");
    const pk = new Map((snap.packages ?? []).filter((p) => p.ok).map((p) => [`${p.registry}:${p.name}`, p]));
    counts.snapshot_packages = (snap.packages ?? []).length;
    counts.snapshot_sources = (snap.sources ?? []).length;
    for (const p of snap.packages ?? []) if (!p.ok) P(`快照中查询失败的包：${p.registry}:${p.name}`);
    for (const e of deps) {
      const label = `依赖 ${e.id}`;
      if (e.kind === "toolchain") {
        const v = fx.rust?.[e.id];
        if (typeof v !== "string") P(`${label}：快照缺少工具链版本`);
        else if (e.candidate_version !== v.split(" ")[0]) P(`${label} 的版本与快照不符：登记 ${e.candidate_version}，快照 ${v}`);
      }
      if (!e.registry) continue;
      const p = pk.get(`${e.registry}:${e.name}`);
      if (!p) {
        P(`${label} 不在注册表快照中`);
        continue;
      }
      if (e.candidate_version !== p.latest) P(`${label} 的版本与快照不符：登记 ${e.candidate_version}，快照 ${p.latest}`);
      if (e.license !== p.license) P(`${label} 的许可与快照不符：登记 ${e.license}，快照 ${p.license}`);
    }
  }

  // ── 六、许可与再分发条件 ──
  const Li = d.licensing;
  if (Li.repository_license?.spdx !== "AGPL-3.0-only") P("仓库许可应为 GNU AGPL 第三版");
  src(Li.repository_license?.source, "仓库许可正文");
  // 许可结论须有正文依据：快照从所引正文的标题句识别出的许可，应与登记的许可一致。
  const licenseTexts = fx.license_texts ?? {};
  const confirmsLicense = (source, spdx) => typeof source?.url === "string" && licenseTexts[source.url]?.[spdx] === true;
  if (!confirmsLicense(Li.repository_license?.source, "AGPL-3.0-only")) P("仓库许可正文未被识别为 GNU AGPL 第 3 版");
  const deliverables = Array.isArray(Li.deliverables) ? Li.deliverables : [];
  for (const name of ["依赖清单", "许可清单", "源码获取入口", "归属声明"]) {
    const hits = deliverables.filter((x) => x.name === name);
    if (hits.length !== 1) {
      P(`授权交付物 ${name} 应恰有一项`);
      continue;
    }
    const owners = tasks([].concat(hits[0].owner ?? []), `授权交付物 ${name}`);
    const rev = tasks([].concat(hits[0].reverify ?? []), `授权交付物 ${name} 的补验`);
    if (!hits[0].where) P(`授权交付物 ${name} 缺少存放位置`);
    for (const r of rev) if (owners.length && owners.every((o) => NOON(r) <= NOON(o))) P(`授权交付物 ${name} 的补验编号应晚于负责编号`);
  }
  for (const x of deliverables) if (!["依赖清单", "许可清单", "源码获取入口", "归属声明"].includes(x.name)) P(`PRD 未列出的授权交付物：${x.name}`);
  const classes = Array.isArray(Li.classes) ? Li.classes : [];
  counts.license_classes = classes.length;
  const classIds = new Set();
  const spdxToClass = new Map();
  for (const c of classes) {
    if (classIds.has(c.id)) P(`许可族重复：${c.id}`);
    classIds.add(c.id);
    if (c.compatible_with_agpl !== true) P(`许可族 ${c.id} 应与 AGPL 兼容`);
    if (!nonEmpty(c.conditions)) P(`许可族 ${c.id} 缺少再分发条件`);
    src(c.source, `许可族 ${c.id} 的正文`);
    for (const s of c.spdx ?? []) spdxToClass.set(s, c.id);
  }
  const forbiddenSpdx = new Set(Li.forbidden?.spdx ?? []);
  const forbiddenPatterns = Array.isArray(Li.forbidden?.patterns) ? Li.forbidden.patterns : [];
  for (const e of deps) {
    const label = `依赖 ${e.id}`;
    if (e.kind === "platform") {
      if (e.license != null || (e.condition ?? []).length) P(`${label}：平台能力不应带许可条件`);
      continue;
    }
    const cond = Array.isArray(e.condition) ? e.condition : [];
    if (!cond.length) {
      P(`${label}：缺少再分发条件`);
      continue;
    }
    for (const c of cond) if (!classIds.has(c)) P(`${label} 的再分发条件引用了未登记的许可族：${c}`);
    const idents = spdxIdentifiers(e.license);
    for (const id of idents) {
      if (forbiddenSpdx.has(id)) P(`${label} 出现不兼容或条件不明的许可：${id}`);
      else if (!spdxToClass.has(id)) P(`${label} 的许可 ${id} 未归入已登记条件的许可族`);
    }
    for (const p of forbiddenPatterns) if (typeof e.license === "string" && e.license.includes(p)) P(`${label} 出现不兼容或条件不明的许可：${e.license}`);
    for (const c of cond) {
      const cls = classes.find((x) => x.id === c);
      if (cls && idents.length && !(cls.spdx ?? []).some((s) => idents.includes(s))) P(`${label} 的再分发条件 ${c} 与许可表达式不符`);
    }
  }

  // ── 七、商业组件边界 ──
  const commercial = Array.isArray(Li.commercial) ? Li.commercial : [];
  for (const id of ["univer", "bits-ui", "lucide", "uplot", "tower"]) if (!commercial.some((c) => c.id === id)) P(`商业边界缺少组件：${id}`);
  for (const c of commercial) {
    const label = `商业组件 ${c.id}`;
    if (!Array.isArray(c.open)) P(`${label}：缺少开源部分`);
    if (!Array.isArray(c.commercial)) P(`${label}：缺少商业部分`);
    if (!(c.open ?? []).length && !(c.commercial ?? []).length) P(`${label}：开源与商业部分均为空`);
    if (!Array.isArray(c.sources) || !c.sources.length) P(`${label}：缺少依据`);
    else for (const s of c.sources) src(s, `${label} 的依据`);
    tasks(c.verify, label);
    // 所引的注册表元数据须给出可用的开源许可（逐项归入已登记的许可族）；仓库接口登记的许可须与开源结论一致。
    for (const s of Array.isArray(c.sources) ? c.sources : []) {
      const meta = fx.npm_latest?.[s?.url];
      if (!meta) continue;
      const idents = spdxIdentifiers(meta.license);
      if (!idents.length || idents.some((i) => !spdxToClass.has(i))) P(`${label}：注册表元数据未给出可用的开源许可：${meta.license}`);
    }
    if (c.id === "univer") {
      if (!(Array.isArray(c.sources) ? c.sources : []).some((s) => confirmsLicense(s, "Apache-2.0"))) P(`${label}：开源部分的许可正文未被识别为 Apache 2.0`);
      const lic = fx.github?.["https://api.github.com/repos/dream-num/univer/license"];
      if (lic && lic.spdx !== "Apache-2.0") P(`${label}：仓库接口登记的许可不是 Apache 2.0：${lic.spdx}`);
    }
    if ((c.commercial ?? []).length && !(typeof c.conclusion === "string" && c.conclusion.includes("不把商业演示功能计为开源能力"))) P(`${label} 的结论未写明不把商业演示功能计为开源能力`);
  }

  // ── 八、字体授权 ──
  const fonts = d.licensing.fonts;
  if (typeof fonts?.ui !== "string" || !fonts.ui.includes("不捆绑")) P("界面字体策略应为不捆绑界面字体");
  const fontCandidates = Array.isArray(fonts?.candidates) ? fonts.candidates : [];
  if (!fontCandidates.length) P("缺少 PDF 字体候选");
  const ofl = classes.find((c) => c.id === "ofl");
  for (const c of fontCandidates) {
    if (!ofl?.spdx?.includes(c.spdx)) P(`字体候选 ${c.name} 的许可 ${c.spdx} 不在已登记的可嵌入许可族`);
    if (!Array.isArray(c.sources) || !c.sources.length) P(`字体候选 ${c.name}：缺少依据`);
    else for (const s of c.sources) src(s, `字体候选 ${c.name} 的依据`);
    if (!(Array.isArray(c.sources) ? c.sources : []).some((s) => confirmsLicense(s, "OFL-1.1"))) P(`字体候选 ${c.name} 的许可正文未被识别为 SIL 开放字体许可 1.1`);
  }
  if (typeof fonts?.conclusion !== "string" || !fonts.conclusion.includes("嵌入")) P("字体结论未写明可嵌入");
  src(fonts?.source, "字体许可正文");
  tasks(fonts?.verify, "字体授权");

  // ── 九、Excel 参考环境授权 ──
  const excel = d.licensing.excel;
  if (!excel?.license_requirement) P("Excel 参考环境缺少许可要求");
  if (!nonEmpty(excel?.must_not_redistribute)) P("Excel 参考环境缺少不再分发的内容");
  if (!nonEmpty(excel?.may_keep)) P("Excel 参考环境缺少可保存的内容");
  if (!Array.isArray(excel?.sources) || !excel.sources.length) P("Excel 参考环境缺少依据");
  else for (const s of excel.sources) src(s, "Excel 参考环境的依据");
  const excelVerify = tasks(excel?.verify, "Excel 参考环境");
  if (!excelVerify.includes("T081")) P("Excel 参考环境的验证编号应指向 T081");

  // ── 十、SQLite 候选版本核查 ──
  const S = d.sqlite;
  if (!S.candidate_version) P("SQLite 候选版本未知");
  else {
    if (S.candidate_version !== fx.sqlite?.version) P(`SQLite 候选版本与快照事实不符：登记 ${S.candidate_version}，快照 ${fx.sqlite?.version}`);
    if (S.rusqlite_version !== fx.sqlite?.rusqlite_version) P("SQLite 驱动版本与快照事实不符");
    const expect = `https://raw.githubusercontent.com/rusqlite/rusqlite/v${S.rusqlite_version}/libsqlite3-sys/sqlite3/sqlite3.h`;
    if (S.header_source?.url !== expect) P("SQLite 版本头文件的来源地址与驱动版本不符");
  }
  src(S.header_source, "SQLite 版本头文件");
  if (!S.source_id) P("缺少 SQLite 源码标识");
  for (const flag of S.fts5?.required_flags ?? []) if (!(fx.sqlite?.compile_flags ?? []).includes(flag)) P(`内置编译选项缺少 ${flag}，FTS5 不可用`);
  src(S.fts5?.source, "FTS5 文档");
  tasks(S.fts5?.verify, "FTS5");
  if (!(fx.sqlite?.rusqlite_features ?? []).includes(S.backup?.required_feature)) P(`rusqlite 特性缺少 ${S.backup?.required_feature}，在线备份接口不可用`);
  src(S.backup?.source, "在线备份接口文档");
  tasks(S.backup?.verify, "在线备份接口");
  const fixes = Array.isArray(S.wal?.named_fixes) ? S.wal.named_fixes : [];
  counts.wal_fixes = fixes.length;
  if (!fixes.length) P("WAL 修复状态未判定：没有登记任何修复");
  const docSentences = fx.sqlite?.wal_doc?.sentences ?? [];
  for (const x of fixes) {
    const included = atLeast(S.candidate_version ?? "0.0.0", x.fixed_in);
    if (x.included !== included) P(`WAL 修复 ${x.name} 的包含判定有误`);
    if (!included) P(`WAL 修复 ${x.name} 未包含在候选版本`);
    if (!nonEmpty(x.quotes)) P(`WAL 修复 ${x.name} 缺少依据`);
    for (const q of x.quotes ?? []) if (!docSentences.includes(q)) P(`WAL 修复 ${x.name} 的依据不在 WAL 文档中`);
    for (const v of x.backports ?? []) if (!atLeast(S.candidate_version ?? "0.0.0", v)) P(`WAL 修复 ${x.name} 的回移版本 ${v} 高于候选版本`);
  }
  for (const s of S.wal?.sources ?? []) src(s, "WAL 文档");
  const snapMentions = new Map((fx.sqlite?.wal_mentions ?? []).map((m) => [m.version, m.mentions]));
  const mentions = Array.isArray(S.wal?.release_log_mentions) ? S.wal.release_log_mentions : [];
  counts.wal_mention_releases = mentions.length;
  for (const m of mentions) {
    if (!atLeast(S.candidate_version ?? "0.0.0", m.version)) P(`发布日志 ${m.version} 高于候选版本`);
    for (const t of m.mentions ?? []) if (!(snapMentions.get(m.version) ?? []).includes(t)) P(`发布日志 ${m.version} 的 WAL 提及不在快照中`);
  }
  if (!fx.sqlite?.window) P("快照缺少 SQLite 发布日志窗口");
  src(S.wasm_target?.source, "WebAssembly 目标支持");
  if (fx.rust?.wasm32_unknown_unknown_std !== true) P("稳定通道清单不提供 WebAssembly 目标的标准库，共享计算核心无法编译到浏览器");
  tasks(S.wasm_target?.verify, "WebAssembly 目标支持");
  tasks(S.verify, "SQLite 核查");

  // ── 十一、MCP 协议与授权规范 ──
  const M = d.mcp;
  const rmcpPkg = (snap?.packages ?? []).find((p) => p.registry === "crates" && p.name === "rmcp");
  if (!M.sdk_version) P("MCP SDK 版本未知");
  else {
    if (M.sdk_version !== rmcpPkg?.latest) P("MCP SDK 版本与注册表快照不符");
    for (const s of M.sources ?? []) if (/\/crates\/rmcp\//.test(s.url ?? "") && !s.url.includes(`/rmcp-v${M.sdk_version}/`)) P("MCP 来源的发布标签与 SDK 版本不符");
  }
  if (!same(M.protocol_versions, fx.rmcp?.protocol_versions)) P("MCP 协议版本与 SDK 事实不符");
  if (M.latest_protocol_version !== fx.rmcp?.constants?.LATEST) P("MCP 最新协议版本与 SDK 事实不符");
  if (!(fx.rmcp?.features ?? []).includes(M.server_feature)) P("MCP 服务端特性不在 SDK 特性清单中");
  if (!(fx.rmcp?.features ?? []).includes(M.client_feature)) P("MCP 客户端特性不在 SDK 特性清单中");
  if (M.second_listen_port !== false) P("远程 MCP 登记了第二监听端口");
  for (const s of M.sources ?? []) src(s, "MCP 依据");
  const auth = M.authorization;
  if (auth?.framework !== "OAuth 2.1" || auth?.resource_server !== true || auth?.protected_resource_metadata !== "RFC 9728") P("MCP 授权规范依据缺失或不符");
  if (!(M.sources ?? []).some((s) => /\/authorization\/index\.(mdx|md|html)/.test(s.url ?? ""))) P("缺少 MCP 授权规范的来源");
  const mcpVerify = tasks(M.verify, "MCP");
  for (const t of ["T135", "T136"]) if (!mcpVerify.includes(t)) P(`MCP 的验证编号应指向 ${t}`);

  // ── 十二、部署边界与二进制分发条件 ──
  const D = d.distribution;
  const targets = Array.isArray(D.targets) ? D.targets : [];
  for (const arch of ["AMD64", "ARM64"]) if (!targets.some((t) => t.arch === arch)) P(`分发目标缺少架构：${arch}`);
  for (const t of targets) {
    if (!nonEmpty(t.candidates)) P(`分发给 ${t.arch} 的目标缺少候选`);
    if (t.decision !== "candidate") P(`分发给 ${t.arch} 的目标未经实测即标为已确定`);
    if (!nonEmpty(t.measure)) P(`分发给 ${t.arch} 的目标缺少实测编号`);
    else tasks(t.measure, `分发给 ${t.arch} 的实测`);
    tasks(t.verify, `分发给 ${t.arch}`);
  }
  const dockerRow = f.textOf("§13/13.3#3") ?? "";
  // 每个候选目标须在稳定通道清单中有工具链与标准库。
  for (const t of targets) {
    for (const triple of t.candidates ?? []) {
      const ti = fx.rust?.targets?.[triple];
      if (!ti) P(`稳定通道清单未登记目标：${triple}`);
      else if (!ti.toolchain || !ti.std) P(`稳定通道清单不提供目标：${triple}`);
    }
  }
  const imageMust = ["同架构发布文件", "必需运行库", "证书", "时区", "授权字体资源"];
  const contents = Array.isArray(D.image?.contents) ? D.image.contents : [];
  const imageForbidden = Array.isArray(D.image?.forbidden) ? D.image.forbidden : [];
  if (!contents.length) P("镜像内容未登记");
  for (const s of imageMust) {
    if (!dockerRow.includes(s)) P(`PRD Docker 行未找到“${s}”，核对规则失效`);
    if (!contents.includes(s)) P(`镜像内容缺少：${s}`);
  }
  for (const x of contents) {
    if (imageForbidden.includes(x)) P(`镜像内容与禁止项重叠：${x}`);
    if (/编译器|Cargo|Node\.js|npm|构建工具|测试设施|浏览器|第二/.test(x)) P(`镜像列入了构建工具或第二服务：${x}`);
  }
  if (!imageForbidden.some((x) => /构建工具/.test(x)) || !imageForbidden.some((x) => /第二/.test(x))) P("镜像禁止项须写明构建工具与第二服务");
  for (const s of ["校验清单", "配置说明", "systemd 服务定义"]) if (!(D.native?.contents ?? []).includes(s)) P(`原生分发物缺少：${s}`);
  if (!(Array.isArray(D.native?.forbidden) && D.native.forbidden.length)) P("原生分发物缺少禁止项");
  for (const k of ["user", "root_filesystem", "compose", "health"]) if (!D.image?.[k]) P(`镜像缺少 ${k}`);
  const pre = D.static_assets?.precompress ?? [];
  if (!pre.includes("brotli") || !pre.includes("gzip") || D.static_assets?.embedded !== true) P("静态资源预压缩或嵌入未登记");
  if (!D.tls?.direct || !D.tls?.proxy) P("TLS 终止方式未登记");
  for (const s of D.sources ?? []) src(s, "分发依据");
  const dockerRef = f.refs.find((r) => r.id === "§16#5");
  // PRD 所列地址在核对时不可达的，须在第 16 节该行登记替代来源；分发依据引用原地址或其替代来源均可。
  const substitutesOf = (row) => new Map(Object.entries(row?.substitutes ?? {}).flatMap(([u, subs]) => [].concat(subs ?? []).map((s) => [s, u])));
  const dockerSubs = substitutesOf((d.references?.rows ?? []).find((r) => r.clause === "§16#5"));
  for (const u of dockerRef?.urls ?? []) {
    if (!(D.sources ?? []).some((s) => s?.url === u || dockerSubs.get(s?.url) === u)) P(`分发依据缺少 PRD 第 16 节所列地址或其登记的替代来源：${u}`);
  }

  // ── 十三、双语术语、消息格式、复数与参数规范 ──
  const I = d.i18n;
  if (I.default !== "zh-CN") P("默认语言应为简体中文");
  if (!same(I.supported, ["zh-CN", "en"])) P("支持的语言应恰为简体中文与英语");
  const idPattern = tryRegExp(I.message_id?.pattern);
  if (!idPattern) P("消息标识格式无效");
  else if (!idPattern.test(I.message_id?.example ?? "")) P("消息标识示例不符合格式");
  if (!nonEmpty(I.message_id?.rules)) P("消息标识缺少规则");
  if (!tryRegExp(I.parameters?.name_pattern)) P("参数命名格式无效");
  if (!nonEmpty(I.parameters?.rules)) P("参数规范缺少规则");
  if (!same(I.plural?.categories?.["zh-CN"], ["other"])) P("简体中文的复数类别应只有 other");
  if (!same(I.plural?.categories?.["en"], ["one", "other"])) P("英语的复数类别应为 one 与 other");
  if (!same(I.fallback_order, ["请求语言", "主体偏好", "简体中文"])) P("语言回退顺序应依次为请求语言、主体偏好、简体中文");
  const t4 = f.textOf("§02/2.3#4") ?? "";
  const t5 = f.textOf("§02/2.3#5") ?? "";
  const need = (text, items, have, label) => {
    for (const s of items) {
      if (!text.includes(s)) P(`PRD 条款未找到“${s}”，核对规则失效`);
      if (have !== null && !have.includes(s)) P(`${label}缺少：${s}`);
    }
  };
  need(t4, ["资源标识", "接口字段", "状态值", "错误码", "工具名", "公式语义", "审计事实"], I.stable_across_languages, "跨语言稳定清单");
  need(t5, ["项目时区", "截止时点", "日历日", "币种", "精度", "原始值", "导入导出数据语义"], I.invariants, "语言选择不得改变的量");
  need(t5, ["日期", "数字", "金额", "百分比", "复数"], I.display_by_language, "按语言显示的量");
  need(t4, ["用户内容", "原件", "已生成文档", "自定义名称"], I.kept_verbatim, "保持原文的内容");
  for (const [surface, rule] of [["站内信息", "按查看者显示"], ["邮件", "按收件人偏好"], ["未知收件人", "按发起时语言"], ["下载报告", "按请求时语言"], ["无交互作业", "采用执行主体偏好"]]) {
    need(f.text23, [surface, rule], null, "PRD 2.3");
    const hit = (I.surface_rules ?? []).find((r) => r.surface === surface);
    if (!hit) P(`语言选择规则缺少表面：${surface}`);
    else if (!String(hit.rule).includes(rule)) P(`表面 ${surface} 的语言选择规则应含“${rule}”`);
  }
  for (const r of I.surface_rules ?? []) if (!f.text23.includes(r.surface)) P(`PRD 2.3 未提及的表面：${r.surface}`);
  if (I.no_model_on_switch !== true) P("切换语言不得调用模型");
  if (!same(I.nav?.["zh-CN"], f.nav)) P("主导航的简体中文名称与 PRD 2.1 不一致");
  const terms = Array.isArray(d.glossary?.terms) ? d.glossary.terms : [];
  counts.glossary = terms.length;
  const enSeen = new Map();
  const zhSeen = new Set();
  for (const t of terms) {
    if (!/^t\d{3}$/.test(t?.id ?? "")) P(`术语编号无效：${t?.id}`);
    if (typeof t?.["zh-CN"] !== "string" || !t["zh-CN"].trim()) P(`术语 ${t?.id} 缺少简体中文`);
    else if (zhSeen.has(t["zh-CN"])) P(`简体中文术语重复：${t["zh-CN"]}`);
    else zhSeen.add(t["zh-CN"]);
    if (typeof t?.en !== "string" || !t.en.trim()) P(`术语缺少英文：${t?.["zh-CN"]}`);
    else {
      if (!/^[A-Z][A-Za-z0-9 .&-]*$/.test(t.en)) P(`英文术语不是句首大写的短标签：${t.en}`);
      const k = t.en.toLowerCase();
      if (enSeen.has(k)) P(`英文术语冲突：${t.en} 同时对应 ${enSeen.get(k)} 与 ${t["zh-CN"]}`);
      else enSeen.set(k, t["zh-CN"]);
    }
  }
  const navTerms = terms.filter((t) => t?.nav);
  if (navTerms.length !== f.nav.length || navTerms.some((t, i) => t["zh-CN"] !== f.nav[i])) P("四个主导航的英文名称数量或顺序与简体中文不一致");
  if (typeof d.glossary?.source !== "string" || !d.glossary.source.includes("翻译子智能体")) P("术语表须注明英文由翻译子智能体生成");
  tasks(I.verify, "双语规范");

  // ── 十四、第 16 节官方资料逐条结论 ──
  const R = d.references;
  const intro = f.textOf("§16#1") ?? "";
  if (R.intro?.clause !== "§16#1") P("第 16 节导语缺少记录");
  for (const item of ["实际依赖版本", "服务配额", "兼容测试结果"]) {
    if (!intro.includes(item)) P(`PRD 第 16 节导语未找到“${item}”，核对规则失效`);
    const hits = (R.intro?.records ?? []).filter((r) => r.item === item);
    if (hits.length !== 1) P(`交付记录 ${item} 应恰有一项`);
    else {
      tasks([].concat(hits[0].owner ?? []), `交付记录 ${item}`);
      tasks([].concat(hits[0].reverify ?? []), `交付记录 ${item} 的补验`);
    }
  }
  for (const row of f.refs) {
    const hits = (R.rows ?? []).filter((r) => r.clause === row.id);
    if (hits.length !== 1) {
      P(`第 16 节官方资料缺少核对结论：${row.id}`);
      continue;
    }
    if (!hits[0].conclusion) P(`第 16 节 ${row.id} 缺少结论`);
    if (!Array.isArray(hits[0].sources) || !hits[0].sources.length) P(`第 16 节 ${row.id} 缺少依据`);
    else for (const s of hits[0].sources) src(s, `第 16 节 ${row.id} 的依据`);
    tasks(hits[0].verify, `第 16 节 ${row.id}`);
    // 结论里写明的版本须与快照事实一致：SQLite 驱动与内置版本、MCP SDK 版本、协议版本数与最新版本。
    const rmcp = (snap?.packages ?? []).find((p) => p.ok && p.registry === "crates" && p.name === "rmcp");
    const stated = {
      "§16#4": [fx.sqlite?.rusqlite_version, fx.sqlite?.version],
      "§16#6": [rmcp?.latest, fx.rmcp?.protocol_versions?.length ? `协议版本 ${fx.rmcp.protocol_versions.length} 个` : null, fx.rmcp?.constants?.LATEST],
    }[row.id];
    for (const v of stated ?? []) if (v && !String(hits[0].conclusion).includes(v)) P(`第 16 节 ${row.id} 的结论未写明快照中的版本：${v}`);
    for (const u of row.urls) {
      const probe = (fx.prd_urls ?? []).find((p) => p.url === u);
      if (!probe) {
        P(`PRD 第 16 节地址未探测：${u}`);
        continue;
      }
      if (probe.ok) continue;
      // 不可达的地址须写明说明，并把替代来源登记为该行依据且抓取成功。
      if (!hits[0].prd_url_note) P(`PRD 第 16 节地址不可达且未写明替代来源：${u}`);
      const subs = [].concat(hits[0].substitutes?.[u] ?? []);
      if (!subs.length) P(`PRD 第 16 节地址不可达且未登记替代依据：${u}`);
      for (const s of subs) {
        const hit = (Array.isArray(hits[0].sources) ? hits[0].sources : []).find((x) => x?.url === s);
        if (!hit) P(`第 16 节 ${row.id} 的替代依据未列入依据：${s}`);
        else src(hit, `第 16 节 ${row.id} 的替代依据`);
      }
    }
  }
  for (const r of R.rows ?? []) if (!f.refs.some((x) => x.id === r.clause)) P(`PRD 第 16 节未列出的官方资料：${r.clause}`);

  // ── 十五、追踪表关联条款落点 ──
  const cited = new Map();
  const fileOf = (name) => name.replace(".json", "");
  for (const name of DECISION_FILES) {
    const data = d[fileOf(name)];
    if (!data) continue;
    const note = (id) => {
      if (typeof id !== "string") return;
      const label = `${fileOf(name)} 引用的条款`;
      if (!BLOCK_ID_RE.test(id)) {
        P(`${label}格式无效：${id}`);
        return;
      }
      if (!f.ids.has(id)) {
        P(`${label}不存在：${id}`);
        return;
      }
      if (!cited.has(id)) cited.set(id, []);
      cited.get(id).push(fileOf(name));
    };
    const scan = (value, key) => {
      if (Array.isArray(value)) {
        for (const v of value) scan(v, key);
      } else if (value && typeof value === "object") {
        for (const [k, v] of Object.entries(value)) scan(v, k);
      } else if ((key === "prd_clause" || key === "clause" || key === "prd_clauses") && typeof value === "string") {
        note(value);
      }
    };
    scan(data, "");
  }
  let trace = null;
  try {
    trace = traceEvaluate(rootDir);
  } catch (e) {
    P(`追踪表无法读取：${String(e.message).slice(0, 60)}`);
  }
  const rows = trace ? trace.rows.filter((r) => Array.isArray(r.impl) && r.impl.includes("T003")) : [];
  const landing = rows.map((r) => ({ id: r.id, block: r.block?.id ?? r.ref, type: r.type, phrase: r.phrase, impl: r.impl, files: cited.get(r.block?.id) ?? [] }));
  counts.trace_rows = rows.length;
  counts.trace_landed = landing.filter((l) => l.files.length).length;
  for (const l of landing) if (!l.files.length) P(`关联条款未在决策记录中落点：${l.id} ${l.block}`);

  return { problems, counts, d, f, fx, landing };
}
