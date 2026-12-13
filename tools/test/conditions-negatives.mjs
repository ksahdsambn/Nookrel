#!/usr/bin/env node
// T004 外部条件与预算登记核对器的反例：在隔离副本上逐类制造偏差，确认 check、due 或 verify 以非零退出并点名该类问题；
// 每类恢复后须重新通过。输出 TAP，任一类不符即退出 1。
//
//   node tools/test/conditions-negatives.mjs
//
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { root, SCRATCH_DIR, BASELINE } from "../nk-lib.mjs";
import { COND_DIR, RENDERED_FILE } from "../nk-conditions.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const TOOLS = path.resolve(HERE, "..");
const REAL_ROOT = path.resolve(TOOLS, "..");
const rootDir = root();
const FILES = ["external-conditions.json", "build-machine.json", "budget.json"];
const EC = "external-conditions.json";
const BUDGET = "budget.json";
const MACHINE = "build-machine.json";

// 原样复制工具、追踪表源、三份规划文档、架构决策源与条件登记源到隔离目录；核对器只读自己目录下的文件。
function makeIsolated() {
  const dir = path.join(rootDir, SCRATCH_DIR, `conditions-negatives-${process.pid}`);
  fs.mkdirSync(path.join(dir, "tools", "trace"), { recursive: true });
  for (const name of fs.readdirSync(TOOLS)) {
    if (/^nk-.*\.mjs$/.test(name)) fs.copyFileSync(path.join(TOOLS, name), path.join(dir, "tools", name));
  }
  for (const name of fs.readdirSync(path.join(TOOLS, "trace"))) fs.copyFileSync(path.join(TOOLS, "trace", name), path.join(dir, "tools", "trace", name));
  fs.copyFileSync(path.join(REAL_ROOT, BASELINE.prd.file), path.join(dir, BASELINE.prd.file));
  fs.copyFileSync(path.join(REAL_ROOT, BASELINE.plan.file), path.join(dir, BASELINE.plan.file));
  fs.copyFileSync(path.join(REAL_ROOT, BASELINE.sessionPlan), path.join(dir, BASELINE.sessionPlan));
  for (const sub of ["architecture", "conditions"]) {
    fs.mkdirSync(path.join(dir, "app", "docs", sub), { recursive: true });
    for (const name of fs.readdirSync(path.join(REAL_ROOT, "app", "docs", sub))) fs.copyFileSync(path.join(REAL_ROOT, "app", "docs", sub, name), path.join(dir, "app", "docs", sub, name));
  }
  return dir;
}

function run(dir, args) {
  const r = spawnSync(process.execPath, [path.join(dir, "tools", "nk-conditions.mjs"), ...args], {
    cwd: rootDir,
    env: { ...process.env, NOOKREL_ROOT: dir },
    encoding: "utf8",
  });
  let out = null;
  try {
    out = JSON.parse(r.stdout.trim().split("\n").pop());
  } catch {
    out = null;
  }
  return { code: r.status, out, stderr: r.stderr };
}
const problemsOf = (r) => (Array.isArray(r.out?.problems) ? r.out.problems.join("\n") : `${JSON.stringify(r.out ?? r.stderr).slice(0, 300)}`);
const rendered = (dir) => path.join(dir, COND_DIR, RENDERED_FILE);
const condFile = (dir, name) => path.join(dir, COND_DIR, name);
const readAll = (dir) => FILES.map((f) => fs.readFileSync(condFile(dir, f), "utf8"));
const restoreAll = (dir, texts) => FILES.forEach((f, i) => fs.writeFileSync(condFile(dir, f), texts[i]));
const item = (j, id) => j.conditions.find((c) => c.id === id);
// 在隔离副本里把一项条件改回缺口（去掉验证记录、事实核对与复验），用于制造“到期仍缺失”。
const asGap = (j, id, by) => {
  const c = item(j, id);
  delete c.verified;
  delete c.reverified;
  c.state = "缺口";
  c.resolve_by = by;
};
// 在隔离副本里给条件写上合成的验证记录，使到期核对不再点名它；事实核对引用已有的预检事实。
const asReady = (j, ids) =>
  ids.forEach((id) =>
    Object.assign(item(j, id), {
      state: "已具备",
      verified: { at: "2026-12-13T16:00:00Z", summary: "隔离副本中的合成验证记录", evidence: ["build-machine.json"] },
      fact_checks: [{ fact: "tools.node", set: true }],
    }),
  );
// 到期核对的反例不依赖真实登记里 EC-02 当时的状态：需要它是缺口就显式改回缺口，需要它已具备就写上合成的验证记录。

// 合成的令牌样式只用于证明扫描能识别，不是任何真实凭据。
const CASES = [
  { id: "B01", title: "缺条件：整类没有登记项", file: EC, expect: "缺少条件类别：邮件", apply: (j) => void j.conditions.splice(j.conditions.findIndex((c) => c.id === "EC-08"), 1) },
  { id: "B02", title: "缺无交互入口", file: EC, expect: "条件 EC-09 缺少无交互入口", apply: (j) => (item(j, "EC-09").unattended_entry = "") },
  { id: "B03", title: "缺限额", file: EC, expect: "条件 EC-10 缺少限额", apply: (j) => (item(j, "EC-10").limits = []) },
  { id: "B04", title: "缺清理", file: EC, expect: "条件 EC-11 缺少清理", apply: (j) => (item(j, "EC-11").cleanup = []) },
  { id: "B05", title: "缺缺失影响", file: EC, expect: "条件 EC-12 缺少缺失影响", apply: (j) => (item(j, "EC-12").missing_impact = " ") },
  { id: "B06", title: "首次使用点无效", file: EC, expect: "条件 EC-13 首次使用点无效：T999", apply: (j) => (item(j, "EC-13").first_use = "T999") },
  { id: "B07", title: "也用于的任务编号无效", file: EC, expect: "条件 EC-16 也用于的任务编号无效：T000", apply: (j) => (item(j, "EC-16").also_used_by = ["T000"]) },
  { id: "B08", title: "首次使用点不在类别范围", file: EC, expect: "条件 EC-15 的首次使用点不在类别“模型”的范围", apply: (j) => (item(j, "EC-15").first_use = "T120") },
  { id: "B09", title: "缺口没有解决时限", file: EC, expect: "条件 EC-20 缺口缺少解决时限", apply: (j) => void delete item(j, "EC-20").resolve_by },
  { id: "B10", title: "解决时限晚于首次使用点", file: EC, expect: "条件 EC-21 的解决时限晚于首次使用点", apply: (j) => (item(j, "EC-21").resolve_by = "T160") },
  { id: "B11", title: "已具备却缺验证记录", file: EC, expect: "条件 EC-03 已具备但缺少验证记录", apply: (j) => void delete item(j, "EC-03").verified },
  { id: "B12", title: "验证证据文件不存在", file: EC, expect: "条件 EC-04 的验证证据文件不存在：nope.json", apply: (j) => (item(j, "EC-04").verified.evidence = ["nope.json"]) },
  { id: "B13", title: "预检事实不满足", file: EC, expect: "预检事实不满足：EC-01 要求 arch 等于", apply: (j) => item(j, "EC-01").fact_checks.push({ fact: "arch", eq: "aarch64" }) },
  { id: "B14", title: "引用预检记录的已具备条件缺事实核对", file: EC, expect: "引用预检记录的已具备条件缺少预检事实核对：EC-04", apply: (j) => (item(j, "EC-04").fact_checks = []) },
  { id: "B15", title: "登记了私钥正文", file: EC, expect: "登记内容含私钥正文", apply: (j) => item(j, "EC-09").cleanup.push("-----BEGIN PRIVATE KEY-----") },
  { id: "B16", title: "登记了令牌样式", file: EC, expect: "登记内容含GitHub 令牌", apply: (j) => item(j, "EC-10").limits.push(`ghp_${"A1b2C3d4E5f6H7i8J9k0L1m2"}`) },
  { id: "B17", title: "登记了带口令的地址", file: EC, expect: "登记内容含带口令的地址", apply: (j) => (item(j, "EC-11").unattended_entry += " https://admin:example-only@host.invalid/") },
  { id: "B18", title: "凭据样式的字段带值", file: EC, expect: "登记内容含疑似凭据值", apply: (j) => (item(j, "EC-12").api_key = "EXAMPLEONLY0123456789") },
  { id: "B19", title: "登记了凭据赋值", file: EC, expect: "登记内容含凭据赋值", apply: (j) => (item(j, "EC-13").purpose += "（password=ExampleOnly12345）") },
  { id: "B20", title: "费用项遗漏外部条件", file: BUDGET, expect: "费用构成未覆盖外部条件：EC-20", apply: (j) => j.costs.forEach((c) => (c.conditions = c.conditions.filter((id) => id !== "EC-20"))) },
  { id: "B21", title: "费用项缺计量方式", file: BUDGET, expect: "费用项 V-12 缺少计量方式", apply: (j) => (j.costs.find((c) => c.id === "V-12").metering = "") },
  { id: "B22", title: "费用项负责编号无效", file: BUDGET, expect: "费用项 V-13 负责编号无效", apply: (j) => (j.costs.find((c) => c.id === "V-13").owner = ["T999"]) },
  { id: "B23", title: "预警阈值被改", file: BUDGET, expect: "容量预警阈值与 PRD 13.4 第 13 条不一致", apply: (j) => (j.capacity.warn_percent = 70) },
  { id: "B24", title: "暂停阈值被改", file: BUDGET, expect: "容量预警阈值与 PRD 13.4 第 13 条不一致", apply: (j) => (j.capacity.pause_percent = 95) },
  { id: "B25", title: "计量对象被删", file: BUDGET, expect: "容量预警对象与 PRD 13.4 第 13 条不一致", apply: (j) => void j.capacity.objects.splice(j.capacity.objects.indexOf("审计"), 1) },
  { id: "B26", title: "容量预警不取更紧者", file: BUDGET, expect: "容量预警须按实际卷容量与配置配额中更紧者计", apply: (j) => (j.capacity.measures = ["配置配额"]) },
  { id: "B27", title: "容量预警负责编号不在追踪表", file: BUDGET, expect: "容量预警的负责编号不在追踪表 13.4 第 13 条的实施编号中", apply: (j) => (j.capacity.owner = ["T009"]) },
  { id: "B28", title: "服务配额补验编号与 T003 不一致", file: BUDGET, expect: "服务配额的补验编号与 T003 的登记不一致", apply: (j) => (j.quotas.reverify = ["T107"]) },
  { id: "B29", title: "服务配额漏登记", file: BUDGET, expect: "服务配额未登记：Tower", apply: (j) => void j.quotas.records.splice(j.quotas.records.findIndex((r) => r.service === "Tower"), 1) },
  { id: "B30", title: "实际依赖版本的补验编号与 T003 不一致", file: BUDGET, expect: "实际依赖版本的补验编号与 T003 的登记不一致", apply: (j) => (j.dependency_versions.reverify = ["T194"]) },
  { id: "B31", title: "预检记录显示远端被修改", file: MACHINE, expect: "构建机预检记录没有写明远端未被修改：precheck-1", apply: (j) => (j.runs[0].remote_modified = true) },
  { id: "B32", title: "主机公钥未固定", file: MACHINE, expect: "构建机的主机公钥未固定或类型重复", apply: (j) => (j.host_keys = []) },
  { id: "B33", title: "预检事实缺失", file: MACHINE, expect: "预检事实缺失：EC-01 引用的 arch", apply: (j) => void delete j.facts.arch },
  { id: "B34", title: "关联条款没有落点", file: EC, expect: "关联条款未落点：R16#1a §16#1", apply: (j) => void j.clauses.splice(j.clauses.findIndex((c) => c.ref === "§16#1"), 1) },
  { id: "B35", title: "条款引文不是 PRD 原文", file: EC, expect: "条款 §15/15.3#4 的引文不是 PRD 原文", apply: (j) => (j.clauses.find((c) => c.ref === "§15/15.3#4").quote += "（附加）") },
  { id: "B36", title: "条款落点不存在", file: EC, expect: "条款 §14/14.2#1 的落点不存在：不存在的章节", apply: (j) => (j.clauses.find((c) => c.ref === "§14/14.2#1").lands_in = ["不存在的章节"]) },
  { id: "B37", title: "缺少必要条款依据", file: EC, expect: "缺少条款依据：§14/14.1#3", apply: (j) => void j.clauses.splice(j.clauses.findIndex((c) => c.ref === "§14/14.1#3"), 1) },
  { id: "B38", title: "任务行引文被改写", file: EC, expect: "登记规则引文与实施计划 T004 行不一致", apply: (j) => (j.basis.rule = "改写后的规则") },
  { id: "B39", title: "状态无效", file: EC, expect: "条件 EC-13 状态无效：待确认", apply: (j) => (item(j, "EC-13").state = "待确认") },
  { id: "B40", title: "缺授权来源与范围", file: EC, expect: "条件 EC-14 缺少授权来源与范围", apply: (j) => (item(j, "EC-14").authorization = "") },
  { id: "B41", title: "提供方无效", file: EC, expect: "条件 EC-07 提供方无效：任何人", apply: (j) => (item(j, "EC-07").provider = "任何人") },
  { id: "B42", title: "条件类别未知", file: EC, expect: "条件 EC-25 的条件类别未知：nothing", apply: (j) => (item(j, "EC-25").category = "nothing") },
  { id: "B43", title: "凭据引用类型无效", file: EC, expect: "条件 EC-08 凭据引用类型无效", apply: (j) => (item(j, "EC-08").secret_refs[0].kind = "inline") },
  { id: "B44", title: "环境变量名无效", file: EC, expect: "条件 EC-09 环境变量名无效：小写名字", apply: (j) => (item(j, "EC-09").secret_refs = [{ kind: "env", ref: "小写名字" }]) },
  { id: "B45", title: "已具备的条件用占位符代替密钥路径", file: EC, expect: "条件 EC-01 已具备的条件须写明具体的密钥文件路径", apply: (j) => (item(j, "EC-01").secret_refs[0].ref = "<待登记>") },
  { id: "B46", title: "密钥文件路径与预检记录不一致", file: EC, expect: "凭据引用不一致：EC-01 与 build-machine.json 的密钥文件路径不同", apply: (j) => (item(j, "EC-01").secret_refs[0].ref += ".bak") },
  { id: "B47", title: "也用于的任务早于首次使用点", file: EC, expect: "条件 EC-06 也用于的任务早于首次使用点", apply: (j) => (item(j, "EC-06").also_used_by = ["T003"]) },
  { id: "B48", title: "缺口改称已具备却没有验证", file: EC, expect: "条件 EC-05 已具备但缺少验证记录", apply: (j) => (item(j, "EC-05").state = "已具备") },
  { id: "B49", title: "条件编号不连续", file: EC, expect: "条件编号无效、重复或不连续：EC-26（第 25 项）", apply: (j) => (item(j, "EC-25").id = "EC-26") },
  { id: "B50", title: "登记源缺失", remove: BUDGET, expect: "登记源缺失或无法解析：budget.json（MISSING）" },
  // T005 起：改动构建机的运行必须引用一项登记时间更早的变更；失败必须说明；首次实际使用的复验须引用不早于原验证的运行记录。
  {
    id: "B51",
    title: "变更运行没有对应的变更登记",
    file: MACHINE,
    expect: "变更运行没有对应的变更登记：change-x",
    apply: (j) => j.runs.push({ id: "change-x", kind: "change", change: "CH-99", started_at: "2026-12-13T16:00:00Z", ended_at: "2026-12-13T16:00:01Z", exit_code: 0, remote_modified: true, scope: "合成的运行", side_effects: "合成的副作用" }),
  },
  {
    id: "B52",
    title: "变更运行不晚于登记时间",
    file: MACHINE,
    expect: "变更运行不晚于登记时间：change-1 与 CH-01",
    apply: (j) => void (j.runs.find((x) => x.kind === "change").started_at = j.changes[0].registered_at),
  },
  { id: "B53", title: "变更运行却写明远端未被修改", file: MACHINE, expect: "变更运行没有写明远端被修改：change-1", apply: (j) => void (j.runs.find((x) => x.kind === "change").remote_modified = false) },
  { id: "B54", title: "只读预检引用了变更登记", file: MACHINE, expect: "只读预检记录不应引用变更登记：precheck-3", apply: (j) => void (j.runs.find((x) => x.id === "precheck-3").change = "CH-01") },
  {
    id: "B55",
    title: "运行记录失败却没有说明",
    file: MACHINE,
    expect: "构建机运行记录失败却没有说明：change-x",
    apply: (j) => j.runs.push({ id: "change-x", kind: "change", change: "CH-01", started_at: "2026-12-13T16:00:00Z", ended_at: "2026-12-13T16:00:01Z", exit_code: 1, remote_modified: true, scope: "合成的运行", side_effects: "合成的副作用" }),
  },
  { id: "B56", title: "变更登记缺少清理", file: MACHINE, expect: "变更登记缺少清理：CH-01", apply: (j) => (j.changes[0].cleanup = []) },
  { id: "B57", title: "变更登记编号不连续", file: MACHINE, expect: "变更登记编号无效、重复或不连续：CH-02", apply: (j) => (j.changes[0].id = "CH-02") },
  { id: "B58", title: "运行记录类型无效", file: MACHINE, expect: "构建机运行记录类型无效：precheck-3", apply: (j) => void (j.runs.find((x) => x.id === "precheck-3").kind = "other") },
  {
    id: "B59",
    title: "首次实际使用复验引用了不存在的运行记录",
    file: EC,
    expect: "条件 EC-03 的首次实际使用复验无效：nope",
    apply: (j) => (item(j, "EC-03").reverified = [{ task: "T005", run: "nope", summary: "合成的复验记录" }]),
  },
  {
    id: "B60",
    title: "首次实际使用复验早于原验证记录",
    file: EC,
    expect: "条件 EC-01 的首次实际使用复验早于原验证记录：precheck-1",
    apply: (j) => (item(j, "EC-01").reverified = [{ task: "T005", run: "precheck-1", summary: "合成的复验记录" }]),
  },
  { id: "B61", title: "变更登记缺少登记时间", file: MACHINE, expect: "变更登记缺少登记时间：CH-01", apply: (j) => void delete j.changes[0].registered_at },
  { id: "B62", title: "变更登记的任务编号无效", file: MACHINE, expect: "变更登记的任务编号无效：CH-01", apply: (j) => (j.changes[0].task = "T999") },
  // 到期核对：到期仍缺失须非零退出并点名；未到期不影响当前任务；登记无效时同样非零退出。
  { id: "D01", title: "未到期的缺口不阻塞", due: "T004", exit: 0, absent: ["EC-02", "EC-05"] },
  { id: "D02", title: "到期仍缺失：构建机工具链", due: "T005", present: ["EC-02"], file: EC, apply: (j) => asGap(j, "EC-02", "T005") },
  { id: "D03", title: "到期仍缺失：双架构测试机", due: "T008", present: ["EC-02", "EC-05", "EC-06", "EC-07"], file: EC, apply: (j) => asGap(j, "EC-02", "T005") },
  { id: "D04", title: "到期仍缺失：字体", due: "T058", present: ["EC-09"], absent: ["EC-20"] },
  { id: "D05", title: "到期仍缺失：备份介质与真机", due: "T153", present: ["EC-20", "EC-21"], absent: ["EC-22"] },
  { id: "D06", title: "任务编号无效", due: "T999", exit: 2 },
  {
    id: "D07",
    title: "补齐后不再点名",
    due: "T008",
    exit: 0,
    absent: ["EC-02", "EC-05", "EC-06", "EC-07"],
    file: EC,
    apply: (j) => asReady(j, ["EC-02", "EC-05", "EC-06", "EC-07"]),
  },
  {
    id: "D08",
    title: "登记无效时到期核对同样不通过",
    due: "T004",
    registryProblems: true,
    file: EC,
    apply: (j) => void delete item(j, "EC-20").resolve_by,
  },
  // 渲染结果与源不一致、被改动或缺失。
  { id: "V01", title: "源变了而渲染结果未重新生成", verify: "source" },
  { id: "V02", title: "渲染结果被改动", verify: "tamper" },
  { id: "V03", title: "渲染结果缺失", verify: "missing" },
  // 不含秘密的扫描：命中介入，干净文件通过。
  { id: "S01", title: "扫描命中令牌样式", scan: "dirty" },
  { id: "S02", title: "扫描干净文件", scan: "clean" },
];

function main() {
  const dir = makeIsolated();
  const out = [];
  let failed = 0;
  const fail = (notes, msg) => {
    failed++;
    notes.push(`# ${msg}`);
  };
  try {
    const base = run(dir, ["check"]);
    const baseOk = base.code === 0;
    if (!baseOk) failed++;
    out.push(`${baseOk ? "ok" : "not ok"} 1 - 隔离副本的登记核对通过${baseOk ? "" : "（${problemsOf(base).slice(0, 200)}）"}`);
    const renderedOk = run(dir, ["render"]).code === 0;
    if (!renderedOk) fail([], "隔离副本无法生成登记");
    CASES.forEach((c, i) => {
      let ok = true;
      const notes = [];
      let broken = null;
      const originals = readAll(dir);
      const renderedBefore = fs.existsSync(rendered(dir)) ? fs.readFileSync(rendered(dir), "utf8") : null;
      try {
        if (c.apply) {
          const j = JSON.parse(fs.readFileSync(condFile(dir, c.file), "utf8"));
          c.apply(j, dir);
          fs.writeFileSync(condFile(dir, c.file), JSON.stringify(j, null, 2) + "\n");
        }
        if (c.remove) fs.unlinkSync(condFile(dir, c.remove));
        if (c.due) {
          broken = run(dir, ["due", "--task", c.due]);
          const ids = (broken.out?.due_missing ?? []).map((x) => x.id);
          const wantExit = c.exit ?? 1;
          if (broken.code !== wantExit) {
            ok = false;
            notes.push(`# due --task ${c.due} 退出 ${broken.code}，预期 ${wantExit}`);
          }
          for (const id of c.present ?? []) if (!ids.includes(id)) {
            ok = false;
            notes.push(`# 未点名到期缺失 ${id}：${ids.join("、") || "无"}`);
          }
          for (const id of c.absent ?? []) if (ids.includes(id)) {
            ok = false;
            notes.push(`# 不应点名 ${id}`);
          }
          if (c.registryProblems && !(broken.out?.registry_problems ?? []).length) {
            ok = false;
            notes.push("# 未报出登记问题");
          }
        } else if (c.verify) {
          if (c.verify === "source") {
            const j = JSON.parse(fs.readFileSync(condFile(dir, BUDGET), "utf8"));
            j.capacity.configured_by += "（改动）";
            fs.writeFileSync(condFile(dir, BUDGET), JSON.stringify(j, null, 2) + "\n");
          } else if (c.verify === "tamper") {
            fs.writeFileSync(rendered(dir), renderedBefore.replace("核对结论", "核对结论（改动）"));
          } else {
            fs.unlinkSync(rendered(dir));
          }
          broken = run(dir, ["verify"]);
          if (broken.code === 0 || broken.out?.ok !== false) {
            ok = false;
            notes.push(`# verify 退出 ${broken.code}，预期非零`);
          }
        } else if (c.scan) {
          const file = path.join(dir, c.scan === "dirty" ? "dirty.txt" : "clean.txt");
          fs.writeFileSync(file, c.scan === "dirty" ? `token=${"ExampleOnly12345678"}\n` : "host 192.0.2.1\n");
          broken = run(dir, ["scan", file]);
          const wantExit = c.scan === "dirty" ? 1 : 0;
          if (broken.code !== wantExit) {
            ok = false;
            notes.push(`# scan 退出 ${broken.code}，预期 ${wantExit}`);
          }
        } else {
          broken = run(dir, ["check"]);
          const text = problemsOf(broken);
          if (broken.code === 0) {
            ok = false;
            notes.push("# 偏差未被识别：check 退出 0");
          } else if (!text.includes(c.expect)) {
            ok = false;
            notes.push(`# 未点名预期问题“${c.expect}”：${text.slice(0, 300)}`);
          }
        }
      } catch (e) {
        ok = false;
        notes.push(`# 制造偏差失败：${e.message}`);
      }
      // 恢复原样后须重新通过；渲染结果被动过的类重新生成后再复核。
      restoreAll(dir, originals);
      if (c.verify || renderedBefore === null) run(dir, ["render"]);
      const restored = run(dir, ["check"]);
      if (restored.code !== 0) {
        ok = false;
        notes.push(`# 恢复后未通过：${problemsOf(restored).slice(0, 300)}`);
      }
      if (c.verify) {
        const again = run(dir, ["verify"]);
        if (again.code !== 0) {
          ok = false;
          notes.push(`# 恢复后 verify 未通过：${JSON.stringify(again.out ?? again.stderr).slice(0, 300)}`);
        }
      }
      if (!ok) failed++;
      out.push(`${ok ? "ok" : "not ok"} ${i + 2} - ${c.id} ${c.title}${broken && broken.code !== null ? `（退出 ${broken.code}）` : ""}`);
      out.push(...notes);
    });
    out.push(`# cases=${CASES.length + 1} failed=${failed} source=${COND_DIR}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  process.stdout.write(out.join("\n") + "\n");
  return failed ? 1 : 0;
}

process.exit(main());
