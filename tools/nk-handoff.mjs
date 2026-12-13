#!/usr/bin/env node
// 交接文件（会话计划第 3 节）：把可自动取得的字段（锁、台账、追踪表、工作区、证据）与人工填写的说明
// 合成 Nookrel-Handoff.md，副本存入证据目录。写入须持锁；verify 不要求持锁，但要求快照、台账、
// 追踪表、工作区与证据彼此一致。
//
//   node tools/nk-handoff.mjs write  --holder <持有标识> --notes <说明.json> [--reason <原因>]
//   node tools/nk-handoff.mjs verify
//
// 说明.json 的字段：build、frozen、next_action、dispatch{result,basis,next_start}、
// entries[{name,command,expected}]、env、datasets、results、must_rerun、coverage、
// external{...}、decisions、pending、risks、recovery{read_from,steps,samples}。
// 未列明的数组元素为字符串。
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  BASELINE,
  LEDGER_FILE,
  TRACE_FILE,
  HANDOFF_FILE,
  EVIDENCE_DIR,
  root,
  sha256,
  sha256File,
  checkBaseline,
  stamp,
  gitState,
  workspaceDigest,
  readLock,
  lockState,
  verifyHolder,
} from "./nk-lib.mjs";
import { loadLedger, derive } from "./nk-ledger.mjs";

const rootDir = root();
// 追踪表核对器取本工具的同目录副本：隔离根目录里没有 tools，只有 NOOKREL_ROOT 指向的工作区。
const TRACE_TOOL = path.join(path.dirname(fileURLToPath(import.meta.url)), "nk-trace.mjs");
const SNAPSHOT_DIR = `${EVIDENCE_DIR}/${BASELINE.dir}/handoff`;
const SECTIONS = ["身份与版本", "进度边界", "工作区", "验证", "外部状态", "待办与风险", "恢复核验", "调度结果", "历次交接索引"];
const DISPATCH_RESULTS = ["接续下一段", "续跑或回退", "等待解阻", "已签收"];
const EXTERNAL_FIELDS = [
  ["services", "服务与进程"],
  ["leases", "作业和租约标识"],
  ["resources", "已创建资源"],
  ["side_effects", "已提交副作用"],
  ["idempotency", "幂等标识"],
  ["cleanup", "清理范围"],
  ["suspend_resume", "暂停或恢复方式"],
  ["credential_refs", "凭据引用（只记引用，不记秘密）"],
  ["not_applicable", "非适用字段及原因"],
];
// 私钥块、常见密钥前缀与“名=值”形式的口令；长摘要属正常内容，不在此列。
const SECRET_PATTERNS = [
  /-----BEGIN [A-Z ]*PRIVATE KEY-----/,
  /\bAKIA[0-9A-Z]{16}\b/,
  /\bgh[pousr]_[A-Za-z0-9]{30,}\b/,
  /\bsk-[A-Za-z0-9_-]{20,}\b/,
  /\b(password|passwd|secret|api[_-]?key|access[_-]?token)\s*[=:]\s*[^\s|]{6,}/i,
];

const log = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
const no = (t) => Number(t.slice(1));
const pad = (n) => `T${String(n).padStart(3, "0")}`;
const asLines = (v) => (Array.isArray(v) ? v.map(String) : v ? [String(v)] : []);
const cell = (s) => String(s).replace(/\|/g, "\\|").replace(/\r?\n/g, " ");
const fileDigest = (file) => (fs.existsSync(file) ? { bytes: fs.statSync(file).size, sha256: sha256File(file) } : null);

function parseArgs(rest) {
  const a = {};
  for (let i = 0; i < rest.length; i++) {
    if (!rest[i].startsWith("--")) continue;
    const k = rest[i].slice(2);
    const v = rest[i + 1];
    a[k] = v && !v.startsWith("--") ? (i++, v) : true;
  }
  return a;
}

// 证据索引：逐文件“相对路径 + 摘要”求总摘要，并按任务计数。交接副本目录与锁归档目录（governance）
// 另行计摘要，不进入总摘要：否则写入本次副本、释放锁都会改变待记录的摘要。
function evidenceIndex() {
  const base = path.join(rootDir, EVIDENCE_DIR, BASELINE.dir);
  const files = [];
  const walk = (rel) => {
    const abs = rel ? path.join(base, rel) : base;
    if (!fs.existsSync(abs)) return;
    for (const ent of fs.readdirSync(abs, { withFileTypes: true }).sort((x, y) => (x.name < y.name ? -1 : 1))) {
      const child = rel ? `${rel}/${ent.name}` : ent.name;
      if (ent.isDirectory()) {
        if (rel === "" && (child === "handoff" || child === "governance")) continue;
        walk(child);
      } else if (ent.isFile()) files.push(child);
    }
  };
  walk("");
  const digestOf = (list) => {
    const h = crypto.createHash("sha256");
    let bytes = 0;
    for (const rel of list) {
      bytes += fs.statSync(path.join(base, rel)).size;
      h.update(`${rel}\0${sha256File(path.join(base, rel))}\n`);
    }
    return { files: list.length, bytes, digest: h.digest("hex").toUpperCase() };
  };
  const govDir = path.join(base, "governance");
  const governance = fs.existsSync(govDir) ? fs.readdirSync(govDir).filter((n) => fs.statSync(path.join(govDir, n)).isFile()).map((n) => `governance/${n}`) : [];
  const perTask = {};
  for (const rel of files) {
    const task = rel.split("/")[0];
    perTask[task] = (perTask[task] ?? 0) + 1;
  }
  return { ...digestOf(files), per_task: perTask, governance: digestOf(governance) };
}

function traceVerify() {
  const r = spawnSync(process.execPath, [TRACE_TOOL, "verify"], {
    cwd: rootDir,
    env: { ...process.env, NOOKREL_ROOT: rootDir },
    encoding: "utf8",
  });
  let out = null;
  try {
    out = JSON.parse(r.stdout.trim().split("\n").pop());
  } catch {
    out = null;
  }
  return { exit: r.status, out };
}

// 台账事实：连续通过范围、各任务检查项、最新失败与阻塞、变更目的、最近一次领取。
function ledgerFacts() {
  const l = loadLedger(rootDir);
  const d = derive(l.records);
  const last = l.records[l.records.length - 1] ?? null;
  let contiguous = 0;
  while (contiguous < BASELINE.taskCount && d[pad(contiguous + 1)]?.status === "通过") contiguous += 1;
  const firstUnpassed = contiguous < BASELINE.taskCount ? pad(contiguous + 1) : null;
  const touched = Object.values(d)
    .filter((t) => t.status !== "未开始")
    .sort((a, b) => no(a.task) - no(b.task));
  const failures = {};
  const purposes = {};
  for (const r of l.records) {
    if (r.type === "check" && r.result?.result && r.result.result !== "通过") failures[`${r.task}@${r.attempt}`] = (failures[`${r.task}@${r.attempt}`] ?? 0) + 1;
    if (r.type === "status" && Array.isArray(r.summary?.changed_files)) {
      for (const f of r.summary.changed_files) purposes[f.path] = { task: r.task, purpose: f.purpose ?? "" };
    }
  }
  const claim = [...l.records].reverse().find((r) => r.type === "claim") ?? null;
  return { ledger: l, derived: d, last, contiguous, firstUnpassed, touched, failures, purposes, claim };
}

function workspaceFacts(purposes) {
  const git = gitState(rootDir);
  const w = workspaceDigest(rootDir);
  const changeState = new Map((git.changes ?? []).map((c) => [c.path, c.state]));
  const files = w.files.map((rel) => ({
    path: rel,
    git: changeState.get(rel) ?? "已提交且未修改",
    ...fileDigest(path.join(rootDir, rel)),
    purpose: purposes[rel]?.purpose ?? "",
    task: purposes[rel]?.task ?? "",
  }));
  return { git, workspace: w, files };
}

function sectionBody(md, name) {
  const start = md.indexOf(`\n## ${name}\n`);
  if (start < 0) return null;
  const rest = md.slice(start + name.length + 4);
  const end = rest.indexOf("\n## ");
  return (end < 0 ? rest : rest.slice(0, end)).trim();
}

function previousIndex(md) {
  const body = md ? sectionBody(md, "历次交接索引") : null;
  if (!body) return [];
  return body.split("\n").filter((l) => l.startsWith("| ") && !l.startsWith("| 时间 |") && !l.startsWith("| ---"));
}

function checkLines(t) {
  return `${t.task}：${t.status}@${t.attempt ?? "无"}，检查项 ${t.checks.passed}/${t.checks.planned} 通过${t.checks.missing.length ? `，未通过或缺记录：${t.checks.missing.join("、")}` : ""}`;
}

function render(c) {
  const o = [];
  const row = (k, v) => o.push(`| ${cell(k)} | ${cell(v)} |`);
  const field = (k, v) => o.push(`- **${k}**：${v}`);
  const bullets = (items, empty) => {
    const l = asLines(items);
    if (!l.length) o.push(`- ${empty}`);
    else for (const x of l) o.push(`- ${x}`);
  };
  o.push("# Nookrel 交接记录", "");
  o.push(`生成于 ${c.time.local}（UTC ${c.time.utc}）。原因：${c.reason}。本文件是当前唯一入口，历次副本保存在 ${SNAPSHOT_DIR}/。`, "");

  o.push("## 身份与版本", "", "| 项目 | 值 |", "| --- | --- |");
  row("会话号 / 尝试号", `${c.session} / 当前任务 ${c.task} 尝试 ${c.attempt}`);
  row("时间与时区", `${c.time.local}；UTC ${c.time.utc}`);
  row("执行者", c.executor);
  row("根路径", rootDir.split(path.sep).join("/"));
  row("分支 / 提交", c.git.is_repo ? `${c.git.branch} / ${c.git.head}` : "非 Git 仓库");
  row("基线摘要（PRD）", `${BASELINE.prd.declared}${c.baseline.docs.prd.matches ? "" : "（当前文件与基线不符）"}`);
  row("基线摘要（实施计划）", `${BASELINE.plan.declared}${c.baseline.docs.plan.matches ? "" : "（当前文件与基线不符）"}`);
  row("基线日期 / 证据目录", `${BASELINE.date} / ${EVIDENCE_DIR}/${BASELINE.dir}/`);
  row("当前构建", c.notes.build ?? "无（尚未产生构建产物）");
  row("冻结候选标识", c.notes.frozen ?? "无（冻结候选在 T160 建立，尚未到达）");
  o.push("");

  o.push("## 进度边界", "", "| 项目 | 值 |", "| --- | --- |");
  row("连续通过至", c.contiguous > 0 ? `${pad(c.contiguous)}（共 ${c.contiguous} 项）` : "尚无通过项");
  row("当前编号与状态", `${c.task}：${c.status}（尝试 ${c.attempt}）`);
  row("首个未通过项", c.firstUnpassed ?? "无");
  row("首个待做动作", c.notes.next_action);
  row("允许的最后编号", c.segment.last ?? "未登记");
  row(
    "应使用的提示词",
    `同一执行权内继续用 Nookrel-Session-Plan.md 第 4 节“会话 ${c.session}”提示词（上限 ${c.segment.last ?? "未登记"}）；中断或换执行者后用第 5 节通用续跑提示词`,
  );
  o.push("");
  o.push("已通过和未通过的检查项：", "");
  bullets(c.touched.map(checkLines), "尚无检查项记录");
  o.push("");

  o.push("## 工作区", "");
  o.push(`工作区摘要（排除锁、台账、追踪表、交接、证据、暂存与构建产物）：${c.workspace.digest}，共 ${c.workspace.file_count} 个文件。`);
  o.push(c.git.is_repo ? `Git 未提交变化 ${c.git.changes?.length ?? 0} 项（本次工作的文件均未提交）。` : "非 Git 仓库，无提交状态。", "");
  o.push("| 路径 | Git 状态 | 字节 | SHA-256 | 登记任务 | 变更目的 |", "| --- | --- | --- | --- | --- | --- |");
  const BASELINE_FILES = new Set([BASELINE.prd.file, BASELINE.plan.file, BASELINE.sessionPlan]);
  for (const f of c.files) {
    const purpose = f.purpose || (BASELINE_FILES.has(f.path) ? "基线原件，未修改" : "未登记变更目的");
    o.push(`| ${cell(f.path)} | ${cell(f.git)} | ${f.bytes} | ${f.sha256} | ${cell(f.task || "—")} | ${cell(purpose)} |`);
  }
  o.push("");
  o.push("记录文件分别校验（内容随执行变化，不进入工作区摘要）：", "");
  field("执行锁", c.lockLine);
  field("台账", `${LEDGER_FILE}：${c.ledgerSha}，记录 ${c.records} 条，末条 ${c.lastId}`);
  field("追踪表", `${TRACE_FILE}：${c.trace.bytes} 字节，SHA-256 ${c.trace.sha256}；verify ${c.trace.exit === 0 ? "退出 0" : `退出 ${c.trace.exit}（不符）`}`);
  field("证据目录", `${EVIDENCE_DIR}/${BASELINE.dir}/：${c.evidence.files} 个文件，索引摘要 ${c.evidence.digest}`);
  o.push("");
  o.push("现有架构决策、接口契约、迁移与兼容限制：", "");
  bullets(c.notes.decisions, "尚无实现层架构决策（T001、T002 只建立执行协议与追踪表）");
  o.push("");

  o.push("## 验证", "");
  o.push("| 测试入口 | 命令 | 预期 |", "| --- | --- | --- |");
  for (const e of c.notes.entries) o.push(`| ${cell(e.name)} | \`${cell(e.command)}\` | ${cell(e.expected)} |`);
  o.push("");
  field("环境版本", `Node ${process.version}，${process.platform} ${process.arch}`);
  bullets(c.notes.env, "无其他环境说明");
  o.push("");
  o.push("数据集：", "");
  bullets(c.notes.datasets, "无外部数据集");
  o.push("");
  o.push("预期与实测：", "");
  bullets(c.notes.results, "见上方各任务检查项");
  o.push("");
  o.push("证据位置及摘要：", "");
  const perTask = Object.entries(c.evidence.per_task).sort(([a], [b]) => no(a) - no(b));
  bullets(perTask.map(([t, n]) => `${EVIDENCE_DIR}/${BASELINE.dir}/${t}/：${n} 个文件`), "尚无证据文件");
  o.push(`总索引摘要 ${c.evidence.digest}（${c.evidence.files} 个文件，${c.evidence.bytes} 字节）。`, "");
  field("锁归档（governance，另计）", `${c.evidence.governance.files} 个文件，摘要 ${c.evidence.governance.digest}`);
  field("最新失败", Object.keys(c.failures).length ? Object.entries(c.failures).map(([k, n]) => `${k} 共 ${n} 条失败或阻塞记录`).join("；") : "无");
  o.push("");
  o.push("必须重跑的回归范围：", "");
  bullets(c.notes.must_rerun, "无");
  o.push("");
  field("双语与部署覆盖", c.notes.coverage);
  o.push("");

  o.push("## 外部状态", "", "| 项目 | 状态 |", "| --- | --- |");
  const ext = c.notes.external ?? {};
  for (const [k, label] of EXTERNAL_FIELDS) row(label, asLines(ext[k]).join("；") || "未登记");
  o.push("");

  o.push("## 待办与风险", "");
  o.push("待办：", "");
  bullets(c.notes.pending, "无");
  o.push("");
  o.push("风险：", "");
  bullets(c.notes.risks, "无");
  o.push("");
  o.push(`下一项所需权限和环境：${c.notes.next_needs ?? "未登记"}`, "");
  o.push("");

  o.push("## 恢复核验", "");
  bullets(c.notes.recovery.read_from, "无");
  o.push("");
  o.push("恢复当前检查项的步骤：", "");
  bullets(c.notes.recovery.steps, "无");
  o.push("");
  o.push(`连续业务样例：${c.notes.recovery.samples}`, "");
  o.push("机器核对字段（verify 按此比对）：", "");
  o.push("```json");
  o.push(JSON.stringify(c.fields, null, 2));
  o.push("```", "");

  o.push("## 调度结果", "", "| 项目 | 值 |", "| --- | --- |");
  row("调度结果", c.dispatch.result);
  row("判断依据", c.dispatch.basis);
  row("下一次启动", c.dispatch.next_start);
  o.push("");

  o.push("## 历次交接索引", "", "| 时间 | 原因 | 快照副本 | 台账末条 | 连续通过至 | 当前项 | 调度结果 |", "| --- | --- | --- | --- | --- | --- | --- |");
  for (const l of c.index) o.push(l);
  o.push("");
  return o.join("\n");
}

function writeAtomic(file, text) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const tmp = `${file}.${process.pid}.tmp`;
  const fd = fs.openSync(tmp, "w");
  fs.writeFileSync(fd, text, "utf8");
  fs.fsyncSync(fd);
  fs.closeSync(fd);
  fs.renameSync(tmp, file);
}

function gather(args) {
  const now = new Date();
  const time = stamp(now);
  const baseline = checkBaseline(rootDir);
  const f = ledgerFacts();
  const lk = readLock(rootDir);
  const lockRec = lk.state === "ok" ? lk.record : null;
  const lockNow = lockRec ? lockState(rootDir, now.getTime()) : lk;
  const trace = { ...fileDigest(path.join(rootDir, TRACE_FILE)), ...traceVerify() };
  const evidence = evidenceIndex();
  const ws = workspaceFacts(f.purposes);
  const notesPath = args.notes;
  if (!notesPath || !fs.existsSync(notesPath)) return { error: "NOTES_MISSING" };
  const notes = JSON.parse(fs.readFileSync(notesPath, "utf8"));
  notes.entries = (notes.entries ?? []).map((e) => ({ name: e.name ?? "", command: e.command ?? "", expected: e.expected ?? "" }));
  notes.recovery = notes.recovery ?? {};
  if (!notes.next_action || !DISPATCH_RESULTS.includes(notes.dispatch?.result) || !notes.dispatch?.basis || !notes.dispatch?.next_start) {
    return { error: "NOTES_INVALID" };
  }
  const task = lockRec?.task ?? f.claim?.task ?? "T001";
  return {
    notes,
    time,
    baseline,
    session: f.claim?.segment?.session ?? lockRec?.session ?? "未登记",
    segment: f.claim?.segment ?? {},
    task,
    attempt: lockRec?.attempt ?? f.claim?.attempt ?? 1,
    status: f.derived[task]?.status ?? "未开始",
    contiguous: f.contiguous,
    firstUnpassed: f.firstUnpassed,
    touched: f.touched,
    failures: f.failures,
    ledger_problems: f.ledger.problems,
    executor: lockRec?.executor ?? f.claim?.executor ?? "未登记",
    git: ws.git,
    workspace: ws.workspace,
    files: ws.files,
    lockLine: lockRec
      ? `${lockNow.state === "held" ? "持有中" : "心跳已过期"}：${lockRec.holder_id}，任务 ${lockRec.task} 尝试 ${lockRec.attempt}，心跳 ${lockRec.heartbeat_at}`
      : `无有效锁（${lk.reason ?? lk.state}）`,
    ledgerSha: fileDigest(path.join(rootDir, LEDGER_FILE))?.sha256 ?? "缺失",
    records: f.ledger.records.length,
    lastId: f.last?.record_id ?? "无",
    trace,
    evidence,
  };
}

function doWrite(args) {
  if (!args.holder) {
    log({ ok: false, code: "MISSING_ARG holder" });
    return 2;
  }
  const hold = verifyHolder(rootDir, args.holder);
  if (!hold.ok) {
    log({ ok: false, code: "NOT_HOLDING", lock: hold.code, note: "未取得锁或已失锁，无权改写交接" });
    return hold.exit;
  }
  const c = gather(args);
  if (c.error) {
    log({ ok: false, code: c.error });
    return 2;
  }
  const problems = [];
  if (!c.baseline.ok) problems.push("BASELINE_MISMATCH");
  if (c.ledger_problems) problems.push(...c.ledger_problems);
  if (c.trace.exit !== 0) problems.push("TRACE_VERIFY_FAILED");
  if (problems.length) {
    log({ ok: false, code: "PRECONDITION_FAILED", problems, hint: "基线、台账与追踪表须先一致：台账状态变化后先运行 node tools/nk-trace.mjs render" });
    return 3;
  }
  const reason = args.reason ?? c.notes.reason ?? "例行更新";
  const previous = fs.existsSync(path.join(rootDir, HANDOFF_FILE)) ? fs.readFileSync(path.join(rootDir, HANDOFF_FILE), "utf8") : "";
  const snapDirAbs = path.join(rootDir, SNAPSHOT_DIR);
  const seq = String((fs.existsSync(snapDirAbs) ? fs.readdirSync(snapDirAbs).filter((n) => n.endsWith(".md")).length : 0) + 1).padStart(3, "0");
  const base = `handoff-${c.time.utc.replace(/[-:]/g, "").replace(/\.\d{3}Z$/, "Z")}-${seq}`;
  const snapshotRel = `${SNAPSHOT_DIR}/${base}.md`;
  const fields = {
    generated_at_utc: c.time.utc,
    reason,
    snapshot: snapshotRel,
    session: c.session,
    task: c.task,
    attempt: c.attempt,
    status: c.status,
    contiguous_passed_through: c.contiguous > 0 ? pad(c.contiguous) : null,
    first_unpassed: c.firstUnpassed,
    ledger_last_record_id: c.lastId,
    ledger_sha256: c.ledgerSha,
    traceability_sha256: c.trace.sha256,
    trace_verify: c.trace.exit === 0,
    evidence_digest: c.evidence.digest,
    evidence_files: c.evidence.files,
    workspace_digest: c.workspace.digest,
    workspace_file_count: c.workspace.file_count,
    git_head: c.git.head ?? null,
    dispatch: c.notes.dispatch.result,
  };
  const index = [...previousIndex(previous), `| ${cell(c.time.local)} | ${cell(reason)} | ${snapshotRel} | ${c.lastId} | ${c.contiguous > 0 ? pad(c.contiguous) : "无"} | ${c.task} ${c.status} | ${c.notes.dispatch.result} |`];
  const text = render({ ...c, reason, fields, index, dispatch: c.notes.dispatch }) + "\n";
  const hit = SECRET_PATTERNS.find((p) => p.test(text));
  if (hit) {
    log({ ok: false, code: "SECRET_PATTERN", pattern: String(hit) });
    return 3;
  }
  // 先写副本与核对字段，重读确认完整后才替换当前入口；旧副本保留。
  fs.mkdirSync(snapDirAbs, { recursive: true });
  const snapAbs = path.join(rootDir, snapshotRel);
  writeAtomic(snapAbs, text);
  const sideAbs = snapAbs.replace(/\.md$/, ".json");
  writeAtomic(sideAbs, JSON.stringify(fields, null, 2) + "\n");
  if (sha256File(snapAbs) !== sha256(Buffer.from(text, "utf8"))) {
    log({ ok: false, code: "SNAPSHOT_CORRUPT", snapshot: snapshotRel });
    return 3;
  }
  writeAtomic(path.join(rootDir, HANDOFF_FILE), text);
  const rootD = fileDigest(path.join(rootDir, HANDOFF_FILE));
  log({
    ok: true,
    op: "write",
    handoff: HANDOFF_FILE,
    snapshot: snapshotRel,
    bytes: rootD.bytes,
    sha256: rootD.sha256,
    snapshot_matches: rootD.sha256 === sha256File(snapAbs),
    ledger_last_record_id: c.lastId,
    task: c.task,
    status: c.status,
  });
  return 0;
}

function doVerify() {
  const problems = [];
  const rootFile = path.join(rootDir, HANDOFF_FILE);
  const md = fs.existsSync(rootFile) ? fs.readFileSync(rootFile, "utf8") : null;
  if (md === null) {
    log({ ok: false, problems: ["HANDOFF_MISSING"] });
    return 3;
  }
  for (const name of SECTIONS) {
    const body = sectionBody(md, name);
    if (body === null) problems.push(`SECTION_MISSING:${name}`);
    else if (!body) problems.push(`SECTION_EMPTY:${name}`);
  }
  const dir = path.join(rootDir, SNAPSHOT_DIR);
  const sidecars = fs.existsSync(dir) ? fs.readdirSync(dir).filter((n) => n.endsWith(".json")).sort() : [];
  if (!sidecars.length) {
    log({ ok: false, problems: [...problems, "SNAPSHOT_MISSING"] });
    return 3;
  }
  const side = JSON.parse(fs.readFileSync(path.join(dir, sidecars[sidecars.length - 1]), "utf8"));
  const snapAbs = path.join(rootDir, side.snapshot);
  if (!fs.existsSync(snapAbs)) problems.push(`SNAPSHOT_MISSING:${side.snapshot}`);
  else if (sha256File(snapAbs) !== sha256File(rootFile)) problems.push("ROOT_DIFFERS_FROM_SNAPSHOT");
  for (const l of previousIndex(md)) {
    const m = /\| (evidence\/[^ |]+\.md) \|/.exec(l);
    if (m && !fs.existsSync(path.join(rootDir, m[1]))) problems.push(`SNAPSHOT_MISSING:${m[1]}`);
  }
  const f = ledgerFacts();
  problems.push(...f.ledger.problems);
  if (f.last?.record_id !== side.ledger_last_record_id) problems.push(`LEDGER_ADVANCED:${side.ledger_last_record_id}->${f.last?.record_id ?? "无"}`);
  if (fileDigest(path.join(rootDir, LEDGER_FILE))?.sha256 !== side.ledger_sha256) problems.push("LEDGER_CHANGED");
  const traceD = fileDigest(path.join(rootDir, TRACE_FILE));
  if (traceD?.sha256 !== side.traceability_sha256) problems.push("TRACEABILITY_CHANGED");
  const tr = traceVerify();
  if (tr.exit !== 0) problems.push("TRACE_VERIFY_FAILED");
  const ev = evidenceIndex();
  if (ev.digest !== side.evidence_digest) problems.push("EVIDENCE_CHANGED");
  const wd = workspaceDigest(rootDir);
  if (wd.digest !== side.workspace_digest) problems.push("WORKSPACE_CHANGED");
  if (!checkBaseline(rootDir).ok) problems.push("BASELINE_MISMATCH");
  const hit = SECRET_PATTERNS.find((p) => p.test(md));
  if (hit) problems.push(`SECRET_PATTERN:${String(hit)}`);
  log({
    ok: problems.length === 0,
    problems,
    snapshot: side.snapshot,
    ledger_last_record_id: side.ledger_last_record_id,
    task: side.task,
    status: side.status,
    contiguous_passed_through: side.contiguous_passed_through,
    first_unpassed: side.first_unpassed,
    dispatch: side.dispatch,
    trace: tr.out,
  });
  return problems.length ? 3 : 0;
}

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  switch (cmd) {
    case "write":
      return doWrite(parseArgs(rest));
    case "verify":
      return doVerify();
    default:
      log({ ok: false, code: "USAGE", usage: "write --holder <id> --notes <file> [--reason <text>] | verify" });
      return 2;
  }
}

process.exit(main());
