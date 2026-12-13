#!/usr/bin/env node
// T004 外部条件与预算登记：授权、首次使用点、无交互入口、限额、清理、缺失影响、缺口与解决时限、
// 构建机预检事实、运行费用构成、容量预警配置、服务配额登记位置，并核对追踪表关联条款的落点。
//
//   node tools/nk-conditions.mjs check             任一问题即非零退出
//   node tools/nk-conditions.mjs render            生成 app/docs/conditions/T004-外部条件与预算登记.md
//   node tools/nk-conditions.mjs verify            从磁盘重读，与按登记源重新生成的结果逐行比对（生成时间一行除外）
//   node tools/nk-conditions.mjs due --task T008   列出到期仍缺失的外部条件；有到期缺失或登记无效即非零退出
//   node tools/nk-conditions.mjs scan <文件...>    只做不含秘密的扫描（归档证据前使用）
//
// 登记源在 app/docs/conditions：external-conditions.json（外部条件与条款依据）、build-machine.json（预检事实）、
// budget.json（费用构成、容量预警、服务配额）。凭据只登记引用，登记源与渲染结果都经密钥样式扫描。零依赖，Node 22+。
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { BASELINE, root, lfNormalized, stamp, sha256, sha256File, log } from "./nk-lib.mjs";
import { parsePrd, evaluate as traceEvaluate } from "./nk-trace.mjs";

export const COND_DIR = "app/docs/conditions";
export const RENDERED_FILE = "T004-外部条件与预算登记.md";
export const SOURCE_FILES = ["external-conditions.json", "build-machine.json", "budget.json"];
const ARCH_DIR = "app/docs/architecture";
const TASK_RE = /^T(0\d\d|[1-8]\d\d|9[0-8]\d|19[0-5])$/;
const taskNo = (t) => Number(t.slice(1));
const isTask = (id) => typeof id === "string" && TASK_RE.test(id) && taskNo(id) >= 1 && taskNo(id) <= BASELINE.taskCount;
const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;

const STATES = ["已具备", "缺口"];
const PROVIDERS = ["用户", "持授权人员", "执行 Agent"];
const SECRET_KINDS = ["file", "env", "none"];
const ENV_NAME = /^[A-Z_][A-Z0-9_]*$/;
const PLACEHOLDER = /^<[^<>]+>$/;
const COST_GROUPS = ["运行", "验证"];
const COST_STATES = ["无新增费用", "已发生", "待确认"];
// 五项内容：首次使用点单独核对；无交互入口与缺失影响是非空文字，限额与清理是非空文字数组。
const FIVE = [
  ["unattended_entry", "无交互入口", (v) => text(v)],
  ["limits", "限额", (v) => listOk(v)],
  ["cleanup", "清理", (v) => listOk(v)],
  ["missing_impact", "缺失影响", (v) => text(v)],
];

// 实施计划 T004 任务行列出的 12 类外部条件与各自的首次使用区间；registry-readonly 是 T003 转来的公共注册表只读查询。
export const CATEGORIES = [
  { id: "build-machine", name: "构建机", plan_label: "预检 T005 构建机", first: "T005", last: "T005" },
  { id: "local-volume", name: "本地卷", plan_label: "T007 本地卷", first: "T007", last: "T007" },
  { id: "multiarch-test-hosts", name: "双架构 Linux 与容器测试机", plan_label: "T008 双架构 Linux 与容器测试机", first: "T008", last: "T008" },
  { id: "mail", name: "邮件", plan_label: "T019 邮件", first: "T019", last: "T019" },
  { id: "fonts", name: "字体", plan_label: "T058 字体", first: "T058", last: "T058" },
  { id: "excel-reference", name: "Excel", plan_label: "T081 Excel", first: "T081", last: "T081" },
  { id: "tower", name: "Tower", plan_label: "T107 Tower", first: "T107", last: "T107" },
  { id: "model-services", name: "模型", plan_label: "T110 至 T116 模型", first: "T110", last: "T116" },
  { id: "clients-callbacks", name: "客户端和回调", plan_label: "T129 至 T143 客户端和回调", first: "T129", last: "T143" },
  { id: "backup-media", name: "独立备份介质", plan_label: "T148 独立备份介质", first: "T148", last: "T148" },
  { id: "real-devices", name: "真机", plan_label: "T153 真机", first: "T153", last: "T153" },
  { id: "endurance-resources", name: "长测资源", plan_label: "T154 至 T182 长测资源", first: "T154", last: "T182" },
  { id: "registry-readonly", name: "公共注册表只读查询", plan_label: null, first: "T003", last: "T160" },
];
export const SECTIONS = [
  "核对结论",
  "追踪表关联条款落点",
  "外部条件登记",
  "构建机预检事实",
  "凭据引用",
  "不含秘密的登记规则",
  "运行费用构成",
  "容量预警配置",
  "服务配额与交付记录位置",
  "缺口与解决时限",
  "条款依据",
];
// 追踪表中实施编号含 T004 的两条交付条款，以及 T004 领取时取出的关联条款。
const REQUIRED_CLAUSES = ["§15/15.3#4", "§16#1", "§13/13.3#5", "§13/13.4#13", "§14/14.1#3", "§14/14.2#1"];
const CAPACITY_CLAUSE = "§13/13.4#13";

// 密钥样式、令牌样式、带口令的地址与凭据赋值；字段名像凭据却带字符串值也计入。
const SECRET_PATTERNS = [
  ["私钥正文", /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/],
  ["GitHub 令牌", /\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}/],
  ["GitHub 细粒度令牌", /\bgithub_pat_[A-Za-z0-9_]{20,}/],
  ["接口密钥", /\bsk-[A-Za-z0-9_-]{16,}/],
  ["云访问密钥", /\bAKIA[0-9A-Z]{16}\b/],
  ["协作工具令牌", /\bxox[baprs]-[A-Za-z0-9-]{10,}/],
  ["服务接口密钥", /\bAIza[0-9A-Za-z_-]{35}\b/],
  ["签名令牌", /\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/],
  ["带口令的地址", /[a-z][a-z0-9+.-]*:\/\/[^/\s:@]+:[^/\s@]+@/i],
  ["凭据赋值", /\b(?:password|passwd|secret|token|api[_-]?key|private[_-]?key)\s*[=:]\s*["']?[A-Za-z0-9+/_.=-]{8,}/i],
];
const SECRET_KEY = /(password|passwd|secret|token|api[_-]?key|private[_-]?key|credential|口令|密码)/i;

// 返回命中列表：文本命中给样式名称，结构命中给字段路径；空数组表示没有命中。
export function secretHits(text, data = null) {
  const hits = SECRET_PATTERNS.filter(([, re]) => re.test(text)).map(([name]) => ({ name, where: null }));
  const walk = (value, key, where) => {
    if (Array.isArray(value)) value.forEach((v, i) => walk(v, key, `${where}[${i}]`));
    else if (value && typeof value === "object") for (const [k, v] of Object.entries(value)) walk(v, k, `${where}.${k}`);
    else if (typeof value === "string" && value.trim() && SECRET_KEY.test(key)) hits.push({ name: "凭据样式的字段带值", where });
  };
  if (data) walk(data, "", "");
  return hits;
}

const text = (v) => typeof v === "string" && v.trim().length > 0;
const listOk = (v) => Array.isArray(v) && v.length > 0 && v.every((s) => typeof s === "string" && s.trim());
const taskListOk = (v) => listOk(v) && v.every(isTask);
const factAt = (facts, name) => name.split(".").reduce((o, k) => (o == null ? undefined : o[k]), facts);
const OPS = {
  eq: (v, x) => JSON.stringify(v) === JSON.stringify(x),
  gte: (v, x) => typeof v === "number" && v >= x,
  lte: (v, x) => typeof v === "number" && v <= x,
  in: (v, x) => Array.isArray(x) && x.includes(v),
  set: (v) => v !== null && v !== undefined && v !== "",
};
const OP_TEXT = { eq: "等于", gte: "不低于", lte: "不高于", in: "属于", set: "已有取值" };
const show = (v) => JSON.stringify(v);

function readSource(dir, name, problems) {
  const file = path.join(dir, name);
  let raw = null;
  try {
    raw = fs.readFileSync(file, "utf8");
    return { raw, data: JSON.parse(raw) };
  } catch (e) {
    problems.push(`登记源缺失或无法解析：${name}（${e.code === "ENOENT" ? "MISSING" : "INVALID"}）`);
    return { raw, data: null };
  }
}

const readText = (file) => (fs.existsSync(file) ? lfNormalized(file).toString("utf8") : null);

// 全量核对，返回结构化结果；check、render、verify 与 due 共用。
export function evaluate(rootDir) {
  const problems = [];
  const P = (s) => problems.push(s);
  const counts = {};
  const dir = path.join(rootDir, COND_DIR);
  const src = {};
  for (const name of SOURCE_FILES) src[name.replace(".json", "")] = readSource(dir, name, problems);
  const d = { registry: src["external-conditions"].data, machine: src["build-machine"].data, budget: src.budget.data };
  if (!d.registry || !d.budget) return { problems, secretProblems: [], counts, d, conditions: [], landing: [], factResults: [], clauses: [] };

  const prd = lfNormalized(path.join(rootDir, BASELINE.prd.file)).toString("utf8");
  const blocks = parsePrd(prd);
  const blockOf = (ref) => blocks.find((b) => b.id === ref) ?? null;
  const planText = readText(path.join(rootDir, BASELINE.plan.file)) ?? "";
  const planRow = planText.split("\n").find((l) => l.startsWith("| T004 |")) ?? "";
  const sessionText = readText(path.join(rootDir, BASELINE.sessionPlan)) ?? "";

  // ---- 引文与登记源
  if (d.registry.schema !== "nookrel-external-conditions/1") P("external-conditions.json 的版本标识无效");
  if (d.machine && d.machine.schema !== "nookrel-build-machine-precheck/1") P("build-machine.json 的版本标识无效");
  if (d.budget.schema !== "nookrel-budget/1") P("budget.json 的版本标识无效");
  if (!DATE_RE.test(d.registry.accessed ?? "") || !DATE_RE.test(d.budget.accessed ?? "")) P("登记源缺少登记日期");
  const basis = d.registry.basis ?? {};
  if (typeof basis.plan_task !== "string" || !basis.plan_task || !planRow.includes(basis.plan_task)) P("任务行引文与实施计划 T004 行不一致");
  if (typeof basis.rule !== "string" || !basis.rule || !planRow.includes(basis.rule)) P("登记规则引文与实施计划 T004 行不一致");
  if (typeof basis.session_rule !== "string" || !basis.session_rule || !sessionText.includes(basis.session_rule)) P("会话规则引文与会话计划不一致");

  // ---- 条件类别：计划任务行点名的每一类都须有登记项
  for (const cat of CATEGORIES) if (cat.plan_label && planRow && !planRow.includes(cat.plan_label)) P(`条件类别的计划名称不在 T004 任务行中：${cat.plan_label}`);
  const catById = new Map(CATEGORIES.map((c) => [c.id, c]));
  const conditions = Array.isArray(d.registry.conditions) ? d.registry.conditions : [];
  counts.conditions = conditions.length;
  for (const c of conditions) if (c && catById.has(c.category)) catById.get(c.category).n = (catById.get(c.category).n ?? 0) + 1;
  for (const cat of CATEGORIES) if (!cat.n) P(`缺少条件类别：${cat.name}`);
  counts.categories = CATEGORIES.filter((c) => c.n).length;

  // ---- 逐项：五项内容、任务编号、状态、凭据引用与预检事实
  const ids = new Set();
  const facts = d.machine?.facts ?? {};
  const factResults = [];
  conditions.forEach((c, index) => {
    if (!c || typeof c !== "object") {
      P(`第 ${index + 1} 项条件不是对象`);
      return;
    }
    const id = typeof c.id === "string" ? c.id : `第 ${index + 1} 项`;
    if (!/^EC-\d{2}$/.test(c.id ?? "") || ids.has(c.id) || Number(c.id.slice(3)) !== index + 1) P(`条件编号无效、重复或不连续：${id}（第 ${index + 1} 项）`);
    if (/^EC-\d{2}$/.test(c.id ?? "")) ids.add(c.id);
    const cat = catById.get(c?.category);
    if (!cat) P(`条件 ${id} 的条件类别未知：${c?.category}`);
    if (!text(c.name)) P(`条件 ${id} 缺少名称`);
    if (!text(c.purpose)) P(`条件 ${id} 缺少首次使用需要什么`);
    for (const [k, label, ok] of FIVE) if (!ok(c[k])) P(`条件 ${id} 缺少${label}`);
    if (!text(c.authorization)) P(`条件 ${id} 缺少授权来源与范围`);
    if (!isTask(c.first_use)) P(`条件 ${id} 首次使用点无效：${c.first_use}`);
    else if (cat && !(taskNo(cat.first) <= taskNo(c.first_use) && taskNo(c.first_use) <= taskNo(cat.last))) {
      P(`条件 ${id} 的首次使用点不在类别“${cat.name}”的范围（${cat.first} 至 ${cat.last}）：${c.first_use}`);
    }
    if (!Array.isArray(c.also_used_by)) P(`条件 ${id} 的“也用于”须为任务编号数组`);
    else {
      for (const t of c.also_used_by) if (!isTask(t)) P(`条件 ${id} 也用于的任务编号无效：${t}`);
      if (isTask(c.first_use) && c.also_used_by.filter(isTask).some((t) => taskNo(t) < taskNo(c.first_use))) P(`条件 ${id} 也用于的任务早于首次使用点`);
    }
    if (!STATES.includes(c.state)) P(`条件 ${id} 状态无效：${c.state}`);
    if (!PROVIDERS.includes(c.provider)) P(`条件 ${id} 提供方无效：${c.provider}`);

    const refs = c.secret_refs ?? [];
    if (!Array.isArray(refs)) P(`条件 ${id} 的凭据引用须为数组`);
    for (const r of refs) {
      if (!r || !SECRET_KINDS.includes(r.kind)) {
        P(`条件 ${id} 凭据引用类型无效`);
        continue;
      }
      if (r.kind === "none") continue;
      if (!text(r.ref)) P(`条件 ${id} 的凭据引用缺少${r.kind === "file" ? "文件路径" : "环境变量名"}`);
      else if (r.kind === "env" && !ENV_NAME.test(r.ref)) P(`条件 ${id} 环境变量名无效：${r.ref}`);
      else if (r.kind === "file" && PLACEHOLDER.test(r.ref) && c.state === "已具备") P(`条件 ${id} 已具备的条件须写明具体的密钥文件路径`);
    }
    if (c.state === "已具备") {
      const v = c.verified;
      if (!v || !Number.isFinite(Date.parse(v.at ?? "")) || !text(v.summary) || !listOk(v.evidence)) P(`条件 ${id} 已具备但缺少验证记录`);
      else {
        const base = path.resolve(rootDir);
        for (const e of v.evidence) {
          const abs = path.resolve(dir, e);
          if (!abs.startsWith(base) || !fs.existsSync(abs)) P(`条件 ${id} 的验证证据文件不存在：${e}`);
        }
      }
      if (c.resolve_by !== undefined && !isTask(c.resolve_by)) P(`条件 ${id} 解决时限无效：${c.resolve_by}`);
    } else if (STATES.includes(c.state)) {
      if (!isTask(c.resolve_by)) P(`条件 ${id} 缺口缺少解决时限`);
      else if (isTask(c.first_use) && taskNo(c.resolve_by) > taskNo(c.first_use)) P(`条件 ${id} 的解决时限晚于首次使用点：${c.resolve_by}`);
      if (c.verified) P(`条件 ${id} 缺口不应带验证记录`);
    }

    const checks = c.fact_checks ?? [];
    if (!Array.isArray(checks)) P(`条件 ${id} 的预检事实核对须为数组`);
    for (const fc of checks) {
      const ops = Object.keys(OPS).filter((k) => fc && k in fc);
      if (!fc || typeof fc.fact !== "string" || !fc.fact || ops.length !== 1) {
        P(`条件 ${id} 的预检事实核对格式无效`);
        continue;
      }
      const actual = d.machine ? factAt(facts, fc.fact) : undefined;
      const ok = d.machine !== null && actual !== undefined && OPS[ops[0]](actual, fc[ops[0]]);
      const brief = ops[0] === "set" ? `${fc.fact} ${OP_TEXT.set}` : `${fc.fact} ${OP_TEXT[ops[0]]} ${show(fc[ops[0]])}`;
      factResults.push({ id, fact: fc.fact, text: brief, actual: actual === undefined ? null : actual, ok });
      if (!d.machine) P(`预检事实文件缺失，无法核对 ${id} 的 ${fc.fact}`);
      else if (actual === undefined) P(`预检事实缺失：${id} 引用的 ${fc.fact} 在 build-machine.json 中不存在`);
      else if (!ok) P(`预检事实不满足：${id} 要求 ${brief}，实测 ${show(actual)}`);
    }
    // 已具备且证据引用预检记录的条件，其可用性须落在具体的事实核对上。
    if (c.state === "已具备" && Array.isArray(c.verified?.evidence) && c.verified.evidence.includes("build-machine.json") && !checks.length) {
      P(`引用预检记录的已具备条件缺少预检事实核对：${id}`);
    }
  });
  counts.ready = conditions.filter((c) => c?.state === "已具备").length;
  counts.gaps = conditions.filter((c) => c?.state === "缺口").length;

  // ---- 构建机运行记录：主机公钥已固定；只读预检不改动远端；改动远端的运行必须对应一项更早登记的变更
  const m = d.machine;
  const runById = new Map();
  if (m) {
    const keys = Array.isArray(m.host_keys) ? m.host_keys : [];
    if (keys.length < 1 || new Set(keys.map((k) => k.type)).size !== keys.length) P("构建机的主机公钥未固定或类型重复");
    for (const k of keys) if (!text(k.type) || !/^SHA256:[A-Za-z0-9+/]{43}$/.test(k.fingerprint ?? "") || !text(k.key)) P("构建机的主机公钥或指纹格式无效");
    const changes = Array.isArray(m.changes) ? m.changes : [];
    const changeById = new Map();
    changes.forEach((c, i) => {
      const label = /^CH-\d{2}$/.test(c?.id ?? "") ? c.id : `第 ${i + 1} 项`;
      if (!/^CH-\d{2}$/.test(c?.id ?? "") || changeById.has(c.id) || Number(c.id.slice(3)) !== i + 1) P(`变更登记编号无效、重复或不连续：${label}`);
      else changeById.set(c.id, c);
      if (!Number.isFinite(Date.parse(c?.registered_at ?? ""))) P(`变更登记缺少登记时间：${label}`);
      if (!isTask(c?.task)) P(`变更登记的任务编号无效：${label}`);
      for (const [k, what] of [["what", "变更内容"], ["limits", "限额"], ["cleanup", "清理"]]) if (!listOk(c?.[k])) P(`变更登记缺少${what}：${label}`);
    });
    const runs = Array.isArray(m.runs) ? m.runs : [];
    if (!runs.length) P("构建机没有预检记录");
    for (const r of runs) {
      runById.set(r?.id, r);
      if (!Number.isInteger(r?.exit_code) || !Number.isFinite(Date.parse(r?.started_at ?? "")) || !Number.isFinite(Date.parse(r?.ended_at ?? ""))) P(`构建机预检记录无效：${r?.id}`);
      if (r?.exit_code !== 0 && !text(r?.note)) P(`构建机运行记录失败却没有说明：${r?.id}`);
      if (r?.kind === undefined || r?.kind === "precheck") {
        if (r?.remote_modified !== false) P(`构建机预检记录没有写明远端未被修改：${r?.id}`);
        if (r?.change !== undefined) P(`只读预检记录不应引用变更登记：${r?.id}`);
      } else if (r?.kind === "change") {
        if (r.remote_modified !== true) P(`变更运行没有写明远端被修改：${r?.id}`);
        const c = changeById.get(r.change);
        if (!c) P(`变更运行没有对应的变更登记：${r?.id}`);
        else if (!(Date.parse(c.registered_at) < Date.parse(r.started_at))) P(`变更运行不晚于登记时间：${r?.id} 与 ${c.id}`);
      } else P(`构建机运行记录类型无效：${r?.id}`);
    }
    if (m.credential_ref?.kind !== "file" || !text(m.credential_ref.ref)) P("构建机的密钥文件引用无效");
    const main = conditions.find((c) => c?.id === "EC-01");
    const own = (main?.secret_refs ?? []).find((r) => r?.kind === "file");
    if (m.credential_ref?.ref && own && own.ref !== m.credential_ref.ref) P("凭据引用不一致：EC-01 与 build-machine.json 的密钥文件路径不同");
    counts.precheck_runs = runs.filter((r) => r?.kind === undefined || r?.kind === "precheck").length;
    counts.change_runs = runs.filter((r) => r?.kind === "change").length;
    counts.failed_runs = runs.filter((r) => r?.exit_code !== 0).length;
    counts.changes = changes.length;
    counts.host_keys = keys.length;
    counts.facts = Object.keys(facts).length;
  }
  // ---- 首次实际使用时的复验：引用的运行记录必须存在，且不早于该条件登记的验证时间
  for (const c of conditions) {
    const list = Array.isArray(c?.reverified) ? c.reverified : [];
    for (const v of list) {
      const run = runById.get(v?.run);
      if (!isTask(v?.task) || !text(v?.summary) || !run) P(`条件 ${c?.id} 的首次实际使用复验无效：${v?.run ?? "未写运行记录"}`);
      else if (Number.isFinite(Date.parse(c.verified?.at ?? "")) && Date.parse(run.started_at) < Date.parse(c.verified.at)) P(`条件 ${c?.id} 的首次实际使用复验早于原验证记录：${v.run}`);
    }
  }

  // ---- 条款依据：引文须是 PRD 原文，落点须是本登记的章节
  const clauseList = Array.isArray(d.registry.clauses) ? d.registry.clauses : [];
  const clauseById = new Map();
  for (const cl of clauseList) {
    const b = cl && blockOf(cl.ref);
    if (!b) {
      P(`条款依据的编号不存在：${cl?.ref}`);
      continue;
    }
    if (clauseById.has(cl.ref)) P(`条款依据重复：${cl.ref}`);
    clauseById.set(cl.ref, cl);
    if (!text(cl.quote) || !b.text.includes(cl.quote)) P(`条款 ${cl.ref} 的引文不是 PRD 原文`);
    if (!listOk(cl.lands_in)) P(`条款 ${cl.ref} 没有落点`);
    else for (const s of cl.lands_in) if (!SECTIONS.includes(s)) P(`条款 ${cl.ref} 的落点不存在：${s}`);
  }
  for (const ref of REQUIRED_CLAUSES) if (!clauseById.has(ref)) P(`缺少条款依据：${ref}`);
  for (const c of conditions) for (const ref of (Array.isArray(c?.clauses) ? c.clauses : [])) if (!clauseById.has(ref)) P(`条件 ${c.id} 引用了未登记的条款依据：${ref}`);
  counts.clauses = clauseList.length;

  // ---- 追踪表关联条款落点：实施编号含 T004 的每一行，其定位短语须出现在某条条款依据的引文中
  let trace = null;
  try {
    trace = traceEvaluate(rootDir);
  } catch (e) {
    P(`追踪表无法读取：${String(e.message).slice(0, 60)}`);
  }
  const rows = trace ? trace.rows.filter((r) => r.block && Array.isArray(r.impl) && r.impl.includes("T004")) : [];
  const landing = rows.map((r) => {
    const cl = [...clauseById.values()].find((x) => x.ref === r.block.id && text(x.quote) && x.quote.includes(r.phrase));
    return { id: r.id, block: r.block.id, type: r.type, phrase: r.phrase, impl: r.impl, reverify: r.reverify, sections: cl ? cl.lands_in : [] };
  });
  for (const l of landing) if (!l.sections.length) P(`关联条款未落点：${l.id} ${l.block}`);
  counts.trace_rows = rows.length;
  counts.trace_landed = landing.filter((l) => l.sections.length).length;

  // ---- 费用构成：每个外部条件至少被一个费用项覆盖
  const b = d.budget;
  const ecIds = [...ids];
  const costs = Array.isArray(b.costs) ? b.costs : [];
  const covered = new Set();
  const costIds = new Set();
  for (const cost of costs) {
    const label = `费用项 ${cost?.id}`;
    if (!/^[RV]-\d{2}$/.test(cost?.id ?? "") || costIds.has(cost.id)) P(`费用项编号无效或重复：${cost?.id}`);
    costIds.add(cost?.id);
    if (!COST_GROUPS.includes(cost?.group)) P(`${label} 分组无效`);
    if (!listOk(cost?.conditions)) P(`${label} 未关联外部条件`);
    else for (const id of cost.conditions) {
      if (!ids.has(id)) P(`${label} 引用了不存在的条件：${id}`);
      covered.add(id);
    }
    if (!text(cost?.item)) P(`${label} 缺少计费项`);
    if (!text(cost?.metering)) P(`${label} 缺少计量方式`);
    if (!text(cost?.basis)) P(`${label} 缺少单价依据`);
    if (!COST_STATES.includes(cost?.state)) P(`${label} 费用状态无效`);
    if (!taskListOk(cost?.owner)) P(`${label} 负责编号无效`);
    if (!taskListOk(cost?.reverify)) P(`${label} 补验编号无效`);
  }
  if (!costs.length) P("费用构成为空");
  for (const id of ecIds) if (!covered.has(id)) P(`费用构成未覆盖外部条件：${id}`);
  counts.costs = costs.length;

  // ---- 容量预警：阈值、计量对象与“取更紧者”须与 PRD 13.4 第 13 条一致，负责编号须是追踪表该条款的实施与补验编号
  const cap = b.capacity ?? {};
  const capBlock = blockOf(CAPACITY_CLAUSE);
  const tm = capBlock && /使用率达 (\d+)% 预警、(\d+)% 暂停新增大作业/.exec(capBlock.text);
  if (!tm) P("无法从 PRD 13.4 第 13 条读出容量预警阈值");
  else if (cap.warn_percent !== Number(tm[1]) || cap.pause_percent !== Number(tm[2])) {
    P(`容量预警阈值与 PRD 13.4 第 13 条不一致：登记 ${cap.warn_percent}% 与 ${cap.pause_percent}%，PRD ${tm[1]}% 与 ${tm[2]}%`);
  }
  const om = capBlock && /分别计量(.+?)。按实际卷容量及配置配额/.exec(capBlock.text);
  const objects = om ? om[1].split(/[、和]/).map((s) => s.trim()) : [];
  if (!objects.length || JSON.stringify(cap.objects ?? null) !== JSON.stringify(objects)) P("容量预警对象与 PRD 13.4 第 13 条不一致");
  if (!Array.isArray(cap.measures) || !["实际卷容量", "配置配额"].every((x) => cap.measures.includes(x)) || cap.tighter_wins !== true) {
    P("容量预警须按实际卷容量与配置配额中更紧者计");
  }
  if (!text(cap.pause_scope) || !capBlock?.text.includes(cap.pause_scope)) P("容量预警的暂停范围与 PRD 13.4 第 13 条不一致");
  if (!text(cap.reserve) || !capBlock?.text.includes(cap.reserve)) P("容量预警的安全余量说明与 PRD 13.4 第 13 条不一致");
  if (!text(cap.exhausted) || !capBlock?.text.includes(cap.exhausted)) P("容量预警的耗尽处理与 PRD 13.4 第 13 条不一致");
  const capRows = trace ? trace.rows.filter((r) => r.block?.id === CAPACITY_CLAUSE) : [];
  const capImpl = new Set(capRows.flatMap((r) => r.impl));
  const capRev = new Set([...capRows.flatMap((r) => r.reverify), "T194"]);
  if (!capRows.length) P("追踪表中没有 13.4 第 13 条的追踪行");
  if (!taskListOk(cap.owner) || !cap.owner.every((t) => capImpl.has(t))) P("容量预警的负责编号不在追踪表 13.4 第 13 条的实施编号中");
  if (!taskListOk(cap.reverify) || !cap.reverify.every((t) => capRev.has(t))) P("容量预警的补验编号不在追踪表 13.4 第 13 条的补验编号中");

  // ---- 第 16 节导语的两项交付记录：实际依赖版本与服务配额，负责与补验编号须覆盖 T003 的登记
  const refsFile = path.join(rootDir, ARCH_DIR, "references.json");
  let t003 = [];
  if (fs.existsSync(refsFile)) {
    try {
      t003 = JSON.parse(fs.readFileSync(refsFile, "utf8"))?.intro?.records ?? [];
    } catch {
      t003 = [];
    }
  }
  const record = (item) => t003.find((r) => r.item === item);
  const covers = (mine, theirs = []) => taskListOk(mine) && theirs.every((t) => mine.includes(t));
  const q = b.quotas ?? {};
  const qs = record("服务配额");
  if (!qs) P("T003 的登记中找不到“服务配额”交付记录");
  else {
    if (!covers(q.owner, qs.owner)) P("服务配额的负责编号与 T003 的登记不一致");
    if (!covers(q.reverify, qs.reverify)) P("服务配额的补验编号与 T003 的登记不一致");
    const services = (/（([^）]+)）/.exec(qs.where ?? "")?.[1] ?? "").split(/[、，]/).filter(Boolean);
    for (const s of services) if (!(q.records ?? []).some((r) => r?.service === s || String(r?.service ?? "").startsWith(`${s}（`))) P(`服务配额未登记：${s}`);
  }
  if (!Array.isArray(q.records) || !q.records.length) P("服务配额登记为空");
  for (const r of q.records ?? []) {
    if (!ids.has(r?.condition)) P(`服务配额引用了不存在的条件：${r?.condition}`);
    if (!text(r?.service)) P("服务配额记录缺少服务名称");
    if (!text(r?.quota)) P(`服务配额 ${r?.service} 未写明配额`);
    if (!taskListOk(r?.reverify)) P(`服务配额 ${r?.service} 的补验编号无效`);
  }
  const dv = b.dependency_versions ?? {};
  const dvs = record("实际依赖版本");
  if (!dvs) P("T003 的登记中找不到“实际依赖版本”交付记录");
  else {
    if (!covers(dv.owner, dvs.owner)) P("实际依赖版本的负责编号与 T003 的登记不一致");
    if (!covers(dv.reverify, dvs.reverify)) P("实际依赖版本的补验编号与 T003 的登记不一致");
    if (typeof dv.snapshot !== "string" || !fs.existsSync(path.join(rootDir, dv.snapshot))) P("实际依赖版本的快照位置不存在");
  }
  counts.quotas = Array.isArray(q.records) ? q.records.length : 0;

  // 不含秘密：三份登记源不得命中密钥样式；登记无问题时，由其生成的登记文本也不得命中。
  const secretProblems = [];
  for (const [name, s] of Object.entries(src)) {
    if (s.raw === null) continue;
    const file = `${name}.json`;
    secretProblems.push(...secretHits(s.raw, s.data).map((h) => (h.where ? `登记内容含疑似凭据值：${file}${h.where}` : `登记内容含${h.name}：${file}`)));
  }
  if (problems.length === 0) secretProblems.push(...secretHits(renderText({ problems, counts, d, conditions, factResults, clauses: clauseList, landing, t003, planRow }, "")).map((h) => (h.where ? `登记内容含疑似凭据值：渲染结果${h.where}` : `登记内容含${h.name}：渲染结果`)));
  counts.secrets = secretProblems.length;

  return { problems, secretProblems, counts, d, conditions, factResults, clauses: clauseList, landing, t003, planRow };
}

// 到期核对：状态不是“已具备”且解决时限不晚于当前任务的条件下，列为到期缺失。
export function due(rootDir, task, ev = null) {
  const e = ev ?? evaluate(rootDir);
  const missing = [];
  const upcoming = [];
  for (const c of e.conditions) {
    if (c?.state === "已具备") continue;
    const item = { id: c?.id, name: c?.name, state: c?.state, provider: c?.provider, first_use: c?.first_use, resolve_by: c?.resolve_by ?? null, missing_impact: c?.missing_impact };
    if (isTask(item.resolve_by) && isTask(task) && taskNo(item.resolve_by) <= taskNo(task)) missing.push(item);
    else upcoming.push(item);
  }
  const order = (u) => (isTask(u.resolve_by) ? taskNo(u.resolve_by) : 999);
  upcoming.sort((a, b) => order(a) - order(b));
  return { ok: missing.length === 0 && e.problems.length === 0, task, registry_problems: e.problems, due_missing: missing, upcoming };
}

const cell = (s) => String(s ?? "").replace(/\|/g, "\\|").replace(/\r?\n/g, " ").trim();
const list = (a) => (Array.isArray(a) && a.length ? a.map(cell).join("；") : "—");
const yes = (v) => (v ? "是" : "否");

// 可读登记：全部内容来自登记源与 PRD 原文，不含手工维护的第二份事实。
export function renderText(ev, generated) {
  const { d, conditions, factResults, clauses, landing, t003, counts } = ev;
  const reg = d.registry ?? {};
  const m = d.machine ?? {};
  const b = d.budget ?? {};
  const o = [];
  const table = (head, rows) => {
    o.push(`| ${head.map(cell).join(" | ")} |`, `| ${head.map(() => "---").join(" | ")} |`, ...rows.map((r) => `| ${r.map(cell).join(" | ")} |`), "");
  };
  const catName = new Map(CATEGORIES.map((c) => [c.id, c.name]));
  const clauseUsers = new Map();
  for (const c of conditions) for (const ref of c.clauses ?? []) (clauseUsers.get(ref) ?? clauseUsers.set(ref, []).get(ref)).push(c.id);
  const clauseOf = (ref) => clauses.find((x) => x.ref === ref) ?? {};
  const gaps = conditions.filter((c) => c.state === "缺口").sort((x, y) => taskNo(x.resolve_by ?? "T999") - taskNo(y.resolve_by ?? "T999"));

  o.push("# T004 外部条件与预算登记", "");
  o.push(`生成于 ${generated}。依据实施计划 T004 任务行、PRD 第 13.3、13.4、14.1、14.2、15.3 节与第 16 节导语及追踪表中实施编号含 T004 的关联条款。`, "");
  o.push("本文件由 `node tools/nk-conditions.mjs render` 从 `app/docs/conditions/` 下的登记源生成，不手工编辑；`verify` 退出 0 表示与源一致。", "");

  o.push(`## 1 ${SECTIONS[0]}`, "");
  table(
    ["项目", "结果"],
    [
      ["外部条件", `${conditions.length} 项，覆盖 ${counts.categories ?? 0} 类（计划任务行 12 类与公共注册表只读查询）；已具备 ${counts.ready ?? 0}，缺口 ${counts.gaps ?? 0}`],
      ["五项内容", "每项都有首次使用点、无交互入口、限额、清理与缺失影响，并写明授权来源与范围"],
      [
        "构建机运行记录",
        `${counts.precheck_runs ?? 0} 次只读预检，固定 ${counts.host_keys ?? 0} 把主机公钥，读取 ${counts.facts ?? 0} 项事实；只读预检未改动远端${counts.change_runs ? `，另有 ${counts.change_runs} 次变更运行，对应 ${counts.changes} 项先登记后执行的变更` : ""}${counts.failed_runs ? `，其中失败 ${counts.failed_runs} 次` : ""}`,
      ],
      ["不含秘密", counts.secrets ? `扫描命中 ${counts.secrets} 处` : "登记源与本文扫描无命中；凭据只有文件路径与环境变量名"],
      ["运行费用构成", `${counts.costs ?? 0} 项费用条目，覆盖全部外部条件`],
      ["容量预警", `使用率达 ${cell(b.capacity?.warn_percent)}% 预警、${cell(b.capacity?.pause_percent)}% ${cell(b.capacity?.pause_scope)}；计量对象 ${(b.capacity?.objects ?? []).length} 类`],
      ["服务配额", `${counts.quotas ?? 0} 项登记；负责 ${list(b.quotas?.owner)}，补验 ${list(b.quotas?.reverify)}`],
      ["关联条款落点", `${counts.trace_landed ?? 0}/${counts.trace_rows ?? 0}`],
      ["问题", `${ev.problems.length} 项${ev.problems.length ? "：" + ev.problems.slice(0, 5).map(cell).join("；") : ""}`],
    ],
  );
  o.push(`登记规则：${cell(reg.basis?.rule)}`, "");
  o.push(`会话规则：${cell(reg.basis?.session_rule)}`, "");

  o.push(`## 2 ${SECTIONS[1]}`, "");
  table(["追踪行", "条款", "类型", "定位短语", "实施编号", "补验编号", "落点"], landing.map((l) => [l.id, l.block, l.type, l.phrase, l.impl.join("、"), (l.reverify ?? []).join("、") || "—", list(l.sections)]));
  for (const l of landing) if (!l.sections.length) o.push(`- 未落点：${cell(l.id)} ${cell(l.block)}`);

  o.push(`## 3 ${SECTIONS[2]}`, "");
  o.push("状态含义：" + Object.entries(reg.states ?? {}).map(([k, v]) => `${k}：${cell(v)}`).join("　"), "");
  table(
    ["编号", "条件", "类别", "首次使用", "也用于", "状态", "提供方", "解决时限"],
    conditions.map((c) => [c.id, c.name, catName.get(c.category) ?? c.category, c.first_use, list(c.also_used_by), c.state, c.provider, c.state === "缺口" ? c.resolve_by : "—"]),
  );
  const checksOf = (id) => factResults.filter((r) => r.id === id);
  for (const c of conditions) {
    table(
      [`编号`, `${c.id} ${c.name}`],
      [
        ["类别", catName.get(c.category) ?? c.category],
        ["首次使用需要什么", c.purpose],
        ["无交互入口", list([c.unattended_entry])],
        ["限额", list(c.limits)],
        ["清理", list(c.cleanup)],
        ["缺失影响", c.missing_impact],
        ["状态", c.state],
        ["提供方", c.provider],
        ["解决时限", c.state === "缺口" ? c.resolve_by : "—"],
        ["授权来源与范围", c.authorization],
        ["验证", c.verified ? `${cell(c.verified.at)}：${cell(c.verified.summary)}（证据 ${list(c.verified.evidence)}）` : "—"],
        ...(c.reverified ?? []).length ? [["首次实际使用复验", (c.reverified ?? []).map((v) => `${cell(v.task)}：${cell(v.summary)}（运行记录 ${cell(v.run)}）`).join("；")]] : [],
        ["预检事实核对", checksOf(c.id).length ? checksOf(c.id).map((r) => `${r.text}，实测 ${show(r.actual)}：${r.ok ? "满足" : "不满足"}`).join("；") : "—"],
        ["条款依据", list(c.clauses)],
      ],
    );
  }

  o.push(`## 4 ${SECTIONS[3]}`, "");
  table(
    ["项目", "内容"],
    [
      ["主机", `${cell(m.host?.address)}，端口 ${cell(m.host?.port)}，用户 ${cell(m.host?.user)}（主机名 ${cell(m.host?.hostname)}）`],
      ["信任依据", m.trust_basis],
      ["本机前提", Object.entries(m.local_prerequisites ?? {}).map(([k, v]) => `${k}：${cell(v)}`).join("；") || "—"],
      ["说明", m.handling],
    ],
  );
  table(["类型", "位数", "指纹", "公钥"], (m.host_keys ?? []).map((k) => [k.type, String(k.bits), k.fingerprint, k.key]));
  table(
    ["变更", "登记时间（UTC）", "任务", "变更内容", "限额", "清理"],
    (m.changes ?? []).map((c) => [c.id, c.registered_at, c.task, list(c.what), list(c.limits), list(c.cleanup)]),
  );
  table(
    ["运行记录", "类型", "开始（UTC）", "结束（UTC）", "退出码", "读取范围或操作", "副作用", "远端被修改", "对应变更"],
    (m.runs ?? []).map((r) => [
      r.id,
      r.kind === "change" ? "变更" : "只读预检",
      r.started_at,
      r.ended_at,
      String(r.exit_code),
      r.scope,
      `${cell(r.side_effects)}${r.note ? `　${cell(r.note)}` : ""}${r.stderr ? `　标准错误：${cell(r.stderr)}` : ""}`,
      yes(r.remote_modified),
      r.change ?? "—",
    ]),
  );
  table(["成员盘", "容量"], (m.disks?.members ?? []).map((x) => [x[0], x[1]]));
  table(["阵列", "容量", "级别", "文件系统", "挂载点"], (m.disks?.raid ?? []).map((r) => [r.name, r.size, r.level, r.fstype, r.mount ?? "—"]));
  table(["地址", "状态码", "耗时（秒）"], Object.entries(m.egress ?? {}).map(([url, e]) => [url, String(e.status), String(e.seconds)]));
  const facts = m.facts ?? {};
  const flat = (obj, prefix = "") => Object.entries(obj).flatMap(([k, v]) => (v && typeof v === "object" && !Array.isArray(v) ? flat(v, `${prefix}${k}.`) : [[`${prefix}${k}`, Array.isArray(v) ? v.join("、") : v === null || v === undefined ? "无" : String(v)]]));
  table(["事实", "取值"], flat(facts));
  table(["条件", "核对", "实测", "结果"], factResults.map((r) => [r.id, r.text, show(r.actual), r.ok ? "满足" : "不满足"]));
  table(
    ["需求（T007、T008）", "对照结果"],
    [
      ["T007 本地卷：同一主机的本地持久卷，不是网络文件系统", `家目录在 ${cell(facts.home_mount_target)}（${cell(facts.root_device)}，${cell(facts.home_fs_type)}），可写：${yes(facts.home_writable)}`],
      ["T008 容器 AMD64：容器运行时可用", `Docker ${cell(facts.docker?.server_version)}，${cell(facts.docker?.os)}/${cell(facts.docker?.arch)}，cgroup v${cell(facts.docker?.cgroup_version)}`],
      ["T008 原生 ARM64：ARM64 主机", `构建机架构 ${cell(facts.arch)}；ARM64 原生测试机为缺口，见 ${gaps.filter((c) => c.id === "EC-06").map((c) => c.resolve_by).join("、") || "—"}`],
      ["T008 容器 ARM64：ARM64 容器运行时", `内核已登记 ARM64 用户态指令模拟：${yes(facts.qemu_aarch64_registered)}；ARM64 容器运行时为缺口`],
      ["T008 原生 AMD64：可安装、可重启的一次性主机", `构建机有 ${facts.logged_in_users} 个登录会话、可用内存 ${cell(facts.mem_available_mib)} MiB，是多人共用的在用主机；一次性测试机为缺口`],
    ],
  );

  o.push(`## 5 ${SECTIONS[4]}`, "");
  o.push(cell(reg.reference_policy), "");
  table(["条件", "类型", "引用", "说明"], conditions.flatMap((c) => (c.secret_refs ?? []).map((r) => [c.id, r.kind, r.ref ?? "—", r.note ?? ""])));
  table(["位置", "类型", "引用", "说明"], m.credential_ref ? [["build-machine.json", m.credential_ref.kind, m.credential_ref.ref, m.credential_ref.note ?? ""]] : []);

  o.push(`## 6 ${SECTIONS[5]}`, "");
  o.push("登记、证据与交接只写凭据的引用：密钥文件路径、环境变量名或占位说明；不写口令、令牌、密钥的值，也不写带口令的地址。核对时扫描私钥正文、常见令牌样式、带口令的地址、凭据赋值，以及字段名像凭据却带字符串值的情况，任何命中即不通过。", "");
  for (const ref of REQUIRED_CLAUSES) {
    const cl = clauseOf(ref);
    if ((cl.lands_in ?? []).includes(SECTIONS[5])) o.push(`- ${ref}：“${cell(cl.quote)}”`, "");
  }

  o.push(`## 7 ${SECTIONS[6]}`, "");
  o.push("运行组是 Nookrel 运行期间的费用构成；验证组是本基线内各项外部条件的计费项。金额未提供给执行 Agent 的条目按“无新增费用”或“待确认”登记，在首次使用任务补记金额。", "");
  table(
    ["编号", "分组", "计费项", "外部条件", "计量方式", "单价依据", "费用状态", "负责编号", "补验编号"],
    (b.costs ?? []).map((c) => [c.id, c.group, c.item, list(c.conditions), c.metering, c.basis, c.state, list(c.owner), list(c.reverify)]),
  );
  for (const ref of ["§15/15.3#4"]) {
    const cl = clauseOf(ref);
    if ((cl.lands_in ?? []).includes(SECTIONS[6])) o.push(`- ${ref}：“${cell(cl.quote)}”`, "");
  }

  const cap = b.capacity ?? {};
  o.push(`## 8 ${SECTIONS[7]}`, "");
  table(
    ["项目", "内容"],
    [
      ["预警阈值", `使用率达 ${cell(cap.warn_percent)}% 预警`],
      ["暂停阈值", `使用率达 ${cell(cap.pause_percent)}% ${cell(cap.pause_scope)}`],
      ["计量对象", list(cap.objects)],
      ["取值", `${list(cap.measures)}中更紧者；${cell(cap.configured_by)}`],
      ["安全余量", cap.reserve],
      ["耗尽处理", cap.exhausted],
      ["负责编号", list(cap.owner)],
      ["补验编号", list(cap.reverify)],
    ],
  );
  o.push(`- ${CAPACITY_CLAUSE}：“${cell(clauseOf(CAPACITY_CLAUSE).quote)}”`, "");

  o.push(`## 9 ${SECTIONS[8]}`, "");
  for (const ref of ["§16#1"]) {
    const cl = clauseOf(ref);
    if ((cl.lands_in ?? []).includes(SECTIONS[8])) o.push(`- ${ref}：“${cell(cl.quote)}”`, "");
  }
  table(["交付记录", "负责编号", "补验编号", "T003 登记的存放位置"], (t003 ?? []).map((r) => [r.item, list(r.owner), list(r.reverify), r.where]));
  table(["服务", "外部条件", "配额", "补验编号"], (b.quotas?.records ?? []).map((r) => [r.service, r.condition, r.quota, list(r.reverify)]));
  table(["项目", "内容"], [["服务配额登记位置", `app/docs/conditions/budget.json 的 quotas；负责 ${list(b.quotas?.owner)}，补验 ${list(b.quotas?.reverify)}`], ["实际依赖版本登记位置", `${cell(b.dependency_versions?.snapshot)}（${cell(b.dependency_versions?.record)}）；负责 ${list(b.dependency_versions?.owner)}，补验 ${list(b.dependency_versions?.reverify)}`]]);

  o.push(`## 10 ${SECTIONS[9]}`, "");
  o.push("缺口到期仍缺失即阻塞：node tools/nk-conditions.mjs due --task <当前任务> 列出解决时限不晚于当前任务、状态仍不是“已具备”的条件，并以非零退出。未到期的缺口不影响当前任务通过；每项条件在首次实际使用时重新验证。", "");
  table(
    ["编号", "条件", "类别", "首次使用", "解决时限", "提供方", "授权状态", "缺失影响"],
    gaps.map((c) => [c.id, c.name, catName.get(c.category) ?? c.category, c.first_use, c.resolve_by, c.provider, c.authorization, c.missing_impact]),
  );

  o.push(`## 11 ${SECTIONS[10]}`, "");
  table(["条款", "PRD 原文", "落点", "关联条件"], clauses.map((c) => [c.ref, c.quote, list(c.lands_in), list(clauseUsers.get(c.ref))]));

  return o.join("\n") + "\n";
}

function scanFiles(files) {
  let hits = 0;
  for (const f of files) {
    let raw;
    try {
      raw = fs.readFileSync(f, "utf8");
    } catch (e) {
      log({ ok: false, file: f, code: e.code === "ENOENT" ? "MISSING" : "UNREADABLE" });
      hits++;
      continue;
    }
    let data = null;
    try {
      data = JSON.parse(raw);
    } catch {
      data = null;
    }
    const found = secretHits(raw, data).map((h) => (h.where ? `${h.name}：${h.where}` : h.name));
    hits += found.length;
    log({ ok: found.length === 0, file: f, bytes: Buffer.byteLength(raw), sha256: sha256(Buffer.from(raw, "utf8")), hits: found });
  }
  return hits ? 1 : 0;
}

function main() {
  const [cmd, flag, arg, ...rest] = process.argv.slice(2);
  const rootDir = root();
  const out = path.join(rootDir, COND_DIR, RENDERED_FILE);
  if (cmd === "check") {
    const ev = evaluate(rootDir);
    const all = [...ev.problems, ...ev.secretProblems];
    log({ ok: all.length === 0, problems: all, ...ev.counts });
    return all.length ? 1 : 0;
  }
  if (cmd === "render") {
    const ev = evaluate(rootDir);
    const all = [...ev.problems, ...ev.secretProblems];
    if (all.length) {
      log({ ok: false, code: "PROBLEMS", problems: all, hint: "先解决问题再生成" });
      return 3;
    }
    const textOut = renderText(ev, stamp().local);
    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.writeFileSync(out, textOut, "utf8");
    log({ ok: true, op: "render", file: `${COND_DIR}/${RENDERED_FILE}`, bytes: Buffer.byteLength(textOut), lines: textOut.split("\n").length - 1, sha256: sha256(Buffer.from(textOut, "utf8")) });
    return 0;
  }
  // 从磁盘重读登记，与按登记源重新生成的结果逐行比对（生成时间一行除外）。
  if (cmd === "verify") {
    if (!fs.existsSync(out)) {
      log({ ok: false, code: "RENDER_MISSING", file: out });
      return 3;
    }
    const disk = fs.readFileSync(out, "utf8").split("\n");
    const ev = evaluate(rootDir);
    const fresh = renderText(ev, "").split("\n");
    const skip = (l) => l.startsWith("生成于 ");
    let firstDiff = null;
    const n = Math.max(disk.length, fresh.length);
    for (let i = 0; i < n; i++) {
      const a = disk[i] ?? null;
      const b = fresh[i] ?? null;
      if (a === b || (a !== null && b !== null && skip(a) && skip(b))) continue;
      firstDiff = i + 1;
      break;
    }
    const all = [...ev.problems, ...ev.secretProblems];
    const ok = firstDiff === null && all.length === 0;
    log({ ok, file: `${COND_DIR}/${RENDERED_FILE}`, bytes: fs.statSync(out).size, sha256: sha256File(out), matches_sources: firstDiff === null, first_diff_line: firstDiff, problems: all, landing: `${ev.counts.trace_landed ?? 0}/${ev.counts.trace_rows ?? 0}` });
    return ok ? 0 : 3;
  }
  if (cmd === "due") {
    if (flag !== "--task" || !isTask(arg ?? "")) {
      log({ ok: false, code: "USAGE", usage: "due --task T008" });
      return 2;
    }
    const r = due(rootDir, arg);
    log({ ok: r.ok, task: r.task, registry_problems: r.registry_problems, due_missing: r.due_missing, upcoming_count: r.upcoming.length, upcoming: r.upcoming.map((u) => `${u.id} 至 ${u.resolve_by}`) });
    return r.ok ? 0 : 1;
  }
  if (cmd === "scan") {
    if (!rest.length && !flag) {
      log({ ok: false, code: "USAGE", usage: "scan <文件...>" });
      return 2;
    }
    return scanFiles([flag, arg, ...rest].filter(Boolean));
  }
  log({ ok: false, code: "USAGE", usage: "check | render | verify | due --task T008 | scan <文件...>" });
  return 2;
}

// 被其他模块导入时不执行命令。
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exit(main());
