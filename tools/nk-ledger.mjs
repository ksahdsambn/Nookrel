#!/usr/bin/env node
// Nookrel 实施台账（实施计划第一章第 2、4、6、7 条；会话计划第 3 节）。
//
//   init    --holder ID                       首次建账；已存在则拒绝（禁止重复初始化）
//   claim   --holder ID --spec spec.json      领取一项：登记有序检查项，状态置为进行中
//   record  --holder ID --results res.json    逐项登记检查结果并把证据入库（不覆盖）
//   status  --holder ID --task T001 --status 通过|失败|阻塞|待复验 [--summary s.json]
//   show    [--task T001]                     只读：最新有效状态与检查项进度
//   verify                                   只读：结构、逐字重绘、证据摘要与基线
//
// 任何写入都要求：持锁（未过期且标识一致）、两份基线摘要一致、台账自身完整。
// 退出码：0 成功；2 用法；3 台账已存在/缺失/损坏；4–7 锁（见 nk-lock.mjs）；
//         10 基线不符；11 证据冲突；12 输入校验失败。
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";
import {
  BASELINE,
  LEDGER_FILE,
  EVIDENCE_DIR,
  root,
  verifyHolder,
  checkBaseline,
  stamp,
  sha256,
  inputVersion,
  toPosix,
  sleepSync,
  log,
} from "./nk-lib.mjs";

const STATUSES = ["未开始", "进行中", "失败", "阻塞", "待复验", "通过"];
const HEADER_MARK = "<!-- nk:header-end -->";
const RECORD_MARK = "<!-- nk:record v1 -->";
const TYPE_LABEL = { claim: "登记领取", check: "检查项结果", status: "状态变更" };
const NAME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const TASK_RE = /^T\d{3}$/;

const ledgerPath = (r) => path.join(r, LEDGER_FILE);

function parseArgs(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith("--")) {
      const next = argv[i + 1];
      if (next === undefined || next.startsWith("--")) out[a.slice(2)] = true;
      else {
        out[a.slice(2)] = next;
        i++;
      }
    } else out._.push(a);
  }
  return out;
}

function need(args, names) {
  for (const n of names) {
    if (args[n] === undefined || args[n] === true) {
      log({ ok: false, code: "MISSING_ARG", arg: n });
      process.exit(2);
    }
  }
}

function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (e) {
    log({ ok: false, code: "INPUT_UNREADABLE", file, error: String(e.message || e) });
    process.exit(12);
  }
}

function headerText(t) {
  return (
    "# Nookrel 实施台账\n\n" +
    `基线 ${BASELINE.date}（PRD SHA-256 \`${BASELINE.prd.declared}\`，实施计划 SHA-256 \`${BASELINE.plan.declared}\`）。` +
    "本文件仅追加；每项状态以最新有效记录为准，取值：未开始、进行中、失败、阻塞、待复验、通过。" +
    `建立于 ${t.local}。\n\n${HEADER_MARK}\n\n`
  );
}

const renderRecord = (rec) =>
  `### ${rec.record_id} · ${rec.task} · ${TYPE_LABEL[rec.type]} · ${rec.status} · 尝试 ${rec.attempt} · ${rec.time_local}\n\n` +
  `${RECORD_MARK}\n\`\`\`json\n${JSON.stringify(rec, null, 2)}\n\`\`\`\n\n`;

const sealHash = (core) => sha256(Buffer.from(JSON.stringify(core), "utf8"));

// 追加前给每条记录接上哈希链：prev 为上一条的 hash，首条为 GENESIS。
function sealChain(records, prevHash) {
  let prev = prevHash;
  for (const rec of records) {
    rec.prev = prev;
    rec.hash = sealHash(rec);
    prev = rec.hash;
  }
}

// 解析台账：记录标识全局连续、哈希链完整，正文必须逐字等于记录的重绘结果。
export function loadLedger(rootDir) {
  const file = ledgerPath(rootDir);
  if (!fs.existsSync(file)) return { exists: false, records: [], problems: ["LEDGER_MISSING"], nextSeq: 1 };
  const text = fs.readFileSync(file, "utf8");
  const end = text.indexOf(HEADER_MARK);
  if (end < 0) return { exists: true, text, records: [], problems: ["HEADER_MARKER_MISSING"], nextSeq: 1 };
  const after = text.slice(end + HEADER_MARK.length);
  const problems = [];
  // 标题以空行结束，其后只能是记录块的逐字重绘。
  const body = after.startsWith("\n\n") ? after.slice(2) : after;
  if (!after.startsWith("\n\n")) problems.push("HEADER_NOT_TERMINATED");
  const records = [];
  const re = /### (REC-(T\d{3})-(\d{4})) · [^\n]*\n\n<!-- nk:record v1 -->\n```json\n([\s\S]*?)\n```\n\n/g;
  let m;
  let expected = 1;
  let prevHash = "GENESIS";
  while ((m = re.exec(body))) {
    let rec = null;
    try {
      rec = JSON.parse(m[4]);
    } catch {
      problems.push(`RECORD_JSON_INVALID:${m[1]}`);
    }
    if (!rec) continue;
    const seq = Number(m[3]);
    if (rec.record_id !== m[1] || rec.task !== m[2]) problems.push(`RECORD_ID_MISMATCH:${m[1]}`);
    if (seq !== expected) problems.push(`RECORD_SEQUENCE:${m[1]}:expected-${expected}`);
    expected = seq + 1;
    if (!STATUSES.includes(rec.status)) problems.push(`BAD_STATUS:${m[1]}`);
    const { hash, ...core } = rec;
    if (rec.prev !== prevHash) problems.push(`RECORD_CHAIN_BROKEN:${m[1]}`);
    if (typeof hash !== "string" || sealHash(core) !== hash) problems.push(`RECORD_HASH_MISMATCH:${m[1]}`);
    prevHash = hash;
    records.push(rec);
  }
  const markers = (body.match(/<!-- nk:record v1 -->/g) || []).length;
  if (markers !== records.length) problems.push(`RECORD_MARKERS_WITHOUT_VALID_BLOCK:${markers}!=${records.length}`);
  if (records.length > 0 && body !== records.map(renderRecord).join("")) problems.push("BODY_NOT_EXACT_RENDER_OF_RECORDS");
  if (records.length === 0 && body.trim() !== "") problems.push("STRAY_CONTENT_AFTER_HEADER");
  return { exists: true, text, body, records, problems, nextSeq: expected };
}

// 最新有效状态：claim 开启一次尝试，check 与 status 更新状态。
export function derive(records) {
  const tasks = {};
  for (const rec of records) {
    let t = tasks[rec.task];
    if (!t) t = tasks[rec.task] = { task: rec.task, status: "未开始", attempt: null, planned: [], results: {}, records: 0 };
    t.records += 1;
    t.last_record_id = rec.record_id;
    t.last_time = rec.time_local;
    if (rec.type === "claim") {
      t.status = "进行中";
      t.attempt = rec.attempt;
      t.planned = rec.check_items.map((c) => c.id);
      t.results = {};
    } else if (rec.type === "check") {
      if (rec.attempt === t.attempt) t.results[rec.result.id] = rec.result.result;
      t.status = rec.status;
    } else if (rec.type === "status") {
      t.status = rec.status;
      t.attempt = rec.attempt;
    }
  }
  for (const t of Object.values(tasks)) {
    t.checks = { planned: t.planned.length, passed: 0, failed: 0, missing: [] };
    for (const id of t.planned) {
      const r = t.results[id];
      if (r === "通过") t.checks.passed += 1;
      else if (r === "失败") t.checks.failed += 1;
      t.checks.missing.push(r === "通过" ? null : `${id}(${r ?? "无记录"})`);
    }
    t.checks.missing = t.checks.missing.filter(Boolean);
    delete t.results;
    delete t.planned;
  }
  return tasks;
}

// 台账写入互斥（仅防同一持有者的并发命令；执行权仍由执行锁决定）。
function withWriteLock(rootDir, fn) {
  const file = path.join(rootDir, ".Nookrel-Progress.md.lock");
  let fd;
  for (let i = 0; fd === undefined; i++) {
    try {
      fd = fs.openSync(file, "wx");
    } catch (e) {
      if (e.code !== "EEXIST") throw e;
      if (i >= 200) throw new Error("LEDGER_WRITE_LOCK_TIMEOUT");
      sleepSync(50);
    }
  }
  try {
    return fn();
  } finally {
    fs.closeSync(fd);
    try {
      fs.unlinkSync(file);
    } catch {
      /* 已移除 */
    }
  }
}

// 证据入库：按基线/任务/尝试/环境/语言分目录；同名不同内容拒绝覆盖。
function storeEvidence(rootDir, task, attempt, item) {
  const name = item.name ?? path.basename(item.src);
  const env = item.env ?? "unspecified";
  if (!NAME_RE.test(name) || !NAME_RE.test(env) || (item.lang && !NAME_RE.test(item.lang))) {
    log({ ok: false, code: "BAD_EVIDENCE_NAME", name, env, lang: item.lang ?? null });
    process.exit(12);
  }
  const parts = [EVIDENCE_DIR, BASELINE.dir, task, `attempt-${attempt}`, env];
  if (item.lang) parts.push(item.lang);
  const dir = path.join(rootDir, ...parts);
  fs.mkdirSync(dir, { recursive: true });
  const dest = path.join(dir, name);
  const bytes = fs.readFileSync(item.src);
  const digest = sha256(bytes);
  if (fs.existsSync(dest)) {
    if (sha256(fs.readFileSync(dest)) !== digest) {
      log({ ok: false, code: "EVIDENCE_EXISTS", dest: toPosix(path.relative(rootDir, dest)) });
      process.exit(11);
    }
  } else fs.writeFileSync(dest, bytes, { flag: "wx" });
  return { path: toPosix(path.relative(rootDir, dest)), sha256: digest, bytes: bytes.length };
}

const sha256File = (file) => sha256(fs.readFileSync(file));

// 某任务某尝试下已入库的全部证据（状态记录的证据索引）。
function evidenceFiles(rootDir, task, attempt) {
  const base = path.join(rootDir, EVIDENCE_DIR, BASELINE.dir, task, `attempt-${attempt}`);
  const out = [];
  const walk = (rel) => {
    const abs = path.join(base, rel);
    if (!fs.existsSync(abs)) return;
    for (const ent of fs.readdirSync(abs, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
      const child = rel ? `${rel}/${ent.name}` : ent.name;
      if (ent.isDirectory()) walk(child);
      else out.push({ path: toPosix(path.relative(rootDir, path.join(base, child))), sha256: sha256File(path.join(base, child)) });
    }
  };
  walk("");
  return out;
}

// 写入前三项只读前提：持锁、基线一致、台账完整。返回 null 表示通过，否则返回退出码。
function precheck(rootDir, holder) {
  const v = verifyHolder(rootDir, holder);
  if (!v.ok) {
    log({ ok: false, code: v.code, op: "ledger-write-refused" });
    return { exit: v.exit };
  }
  const b = checkBaseline(rootDir);
  if (!b.ok) {
    log({ ok: false, code: "BASELINE_MISMATCH", prd: b.docs.prd.matches, plan: b.docs.plan.matches, cross: b.cross });
    return { exit: 10 };
  }
  const ledger = loadLedger(rootDir);
  if (!ledger.exists || ledger.problems.length) {
    log({ ok: false, code: ledger.exists ? "LEDGER_CORRUPT" : "LEDGER_MISSING", problems: ledger.problems });
    return { exit: 3 };
  }
  return { ok: true, v, b, ledger };
}

// 追加记录：前提复核 → 取台账写锁 → 再复核 → 哈希链 → 追加。
function write(rootDir, holder, build) {
  const pre = precheck(rootDir, holder);
  if (!pre.ok) return pre.exit;
  return withWriteLock(rootDir, () => {
    const again = precheck(rootDir, holder);
    if (!again.ok) return again.exit;
    const recs = build(again.ledger, again.v, again.b);
    if (!Array.isArray(recs)) return recs;
    sealChain(recs, again.ledger.records.length ? again.ledger.records[again.ledger.records.length - 1].hash : "GENESIS");
    fs.appendFileSync(ledgerPath(rootDir), recs.map(renderRecord).join(""));
    log({ ok: true, op: "ledger-append", records: recs.map((r) => r.record_id), status: recs[recs.length - 1].status });
    return 0;
  });
}

const nextId = (ledger, task) => `REC-${task}-${String(ledger.nextSeq++).padStart(4, "0")}`;

function baseOf(ledger, v, fields) {
  const t = stamp();
  return {
    record_id: nextId(ledger, fields.task),
    task: fields.task,
    type: fields.type,
    attempt: fields.attempt,
    status: fields.status,
    time_local: t.local,
    time_utc: t.utc,
    executor: v.state.record.executor,
    holder_id: v.state.record.holder_id,
    session: v.state.record.session ?? null,
  };
}

function doInit(args, rootDir) {
  need(args, ["holder"]);
  if (fs.existsSync(ledgerPath(rootDir))) {
    log({ ok: false, code: "ALREADY_EXISTS", file: LEDGER_FILE });
    return 3;
  }
  const v = verifyHolder(rootDir, args.holder);
  if (!v.ok) {
    log({ ok: false, code: v.code, op: "ledger-init-refused" });
    return v.exit;
  }
  const b = checkBaseline(rootDir);
  if (!b.ok) {
    log({ ok: false, code: "BASELINE_MISMATCH", prd: b.docs.prd.matches, plan: b.docs.plan.matches, cross: b.cross });
    return 10;
  }
  fs.writeFileSync(ledgerPath(rootDir), headerText(stamp()), { flag: "wx" });
  log({ ok: true, op: "ledger-init", file: LEDGER_FILE });
  return 0;
}

function doClaim(args, rootDir) {
  need(args, ["holder", "spec"]);
  const spec = readJson(args.spec);
  const bad = [];
  if (!TASK_RE.test(spec.task ?? "")) bad.push("task");
  if (!Number.isInteger(spec.attempt) || spec.attempt < 1) bad.push("attempt");
  if (!Array.isArray(spec.check_items) || spec.check_items.length === 0) bad.push("check_items");
  const ids = new Set();
  for (const c of spec.check_items ?? []) {
    for (const k of ["id", "title", "precondition", "sample", "step", "expected", "fail_if"]) {
      if (typeof c[k] !== "string" || c[k].trim() === "") bad.push(`check_items.${c?.id ?? "?"}.${k}`);
    }
    if (ids.has(c?.id)) bad.push(`duplicate:${c?.id}`);
    ids.add(c?.id);
    if (c.follow_up !== undefined && c.follow_up !== null && !TASK_RE.test(c.follow_up)) bad.push(`check_items.${c?.id}.follow_up`);
  }
  if (typeof spec.requirement !== "string" || !spec.requirement.trim()) bad.push("requirement");
  if (bad.length) {
    log({ ok: false, code: "SPEC_INVALID", fields: bad });
    return 12;
  }
  return write(rootDir, args.holder, (ledger, v, b) => {
    const rec = baseOf(ledger, v, { task: spec.task, type: "claim", attempt: spec.attempt, status: "进行中" });
    Object.assign(rec, {
      segment: spec.segment ?? null,
      baseline: {
        date: BASELINE.date,
        dir: BASELINE.dir,
        prd_sha256: b.docs.prd.sha256,
        plan_sha256: b.docs.plan.sha256,
        session_plan_raw_sha256: b.docs.sessionPlan ? b.docs.sessionPlan.raw_sha256 : null,
      },
      input_version: inputVersion(rootDir),
      // 领取前的人工规则核对（T006 接入自动校验前由执行 Agent 逐项核对并写明）。
      prior_check: spec.prior_check ?? null,
      requirement: spec.requirement,
      license_requirement: spec.license_requirement ?? null,
      prd_refs: spec.prd_refs ?? [],
      plan_refs: spec.plan_refs ?? [],
      session_refs: spec.session_refs ?? [],
      check_items: spec.check_items,
      followups: spec.followups ?? [],
    });
    return [rec];
  });
}

function doRecord(args, rootDir) {
  need(args, ["holder", "results"]);
  const res = readJson(args.results);
  const bad = [];
  if (!TASK_RE.test(res.task ?? "")) bad.push("task");
  if (!Number.isInteger(res.attempt) || res.attempt < 1) bad.push("attempt");
  if (!Array.isArray(res.results) || res.results.length === 0) bad.push("results");
  for (const r of res.results ?? []) {
    if (typeof r.id !== "string" || !r.id) bad.push("results.id");
    if (!["通过", "失败", "阻塞"].includes(r.result)) bad.push(`results.${r.id}.result`);
    if (typeof r.actual !== "string" || !r.actual.trim()) bad.push(`results.${r.id}.actual`);
  }
  if (bad.length) {
    log({ ok: false, code: "RESULTS_INVALID", fields: bad });
    return 12;
  }
  // 先复核持锁、基线与台账完整性；之后证据才入库，任何冲突都在追加台账之前失败。
  const pre = precheck(rootDir, args.holder);
  if (!pre.ok) return pre.exit;
  const prepared = res.results.map((r) => ({
    ...r,
    evidence: (r.evidence ?? []).map((e) => storeEvidence(rootDir, res.task, res.attempt, { env: res.env, ...e })),
  }));
  return write(rootDir, args.holder, (ledger, v) => {
    const cur = derive(ledger.records)[res.task];
    if (!cur || cur.status === "未开始") {
      log({ ok: false, code: "TASK_NOT_CLAIMED", task: res.task });
      return 12;
    }
    if (cur.attempt !== res.attempt) {
      log({ ok: false, code: "STALE_ATTEMPT", open_attempt: cur.attempt, given: res.attempt });
      return 12;
    }
    const out = [];
    let status = cur.status;
    for (const r of prepared) {
      if (r.result === "失败") status = "失败";
      else if (r.result === "阻塞" && status !== "失败") status = "阻塞";
      const rec = baseOf(ledger, v, { task: res.task, type: "check", attempt: res.attempt, status });
      rec.result = { id: r.id, result: r.result, actual: r.actual, evidence: r.evidence, note: r.note ?? null };
      out.push(rec);
    }
    return out;
  });
}

function doStatus(args, rootDir) {
  need(args, ["holder", "task", "status"]);
  const status = args.status;
  if (!TASK_RE.test(args.task) || !STATUSES.includes(status) || status === "未开始") {
    log({ ok: false, code: "STATUS_INVALID", task: args.task, status });
    return 12;
  }
  const summary = args.summary ? readJson(args.summary) : {};
  return write(rootDir, args.holder, (ledger, v) => {
    const cur = derive(ledger.records)[args.task];
    if (!cur) {
      log({ ok: false, code: "TASK_NOT_CLAIMED", task: args.task });
      return 12;
    }
    const rec = baseOf(ledger, v, { task: args.task, type: "status", attempt: cur.attempt, status });
    rec.summary = {
      ...summary,
      attempt: cur.attempt,
      checks: cur.checks,
      evidence_index: evidenceFiles(rootDir, args.task, cur.attempt),
    };
    return [rec];
  });
}

function doShow(args, rootDir) {
  const l = loadLedger(rootDir);
  const cur = derive(l.records);
  if (args.task) {
    const t = cur[args.task] ?? { task: args.task, status: "未开始" };
    const items = [...l.records].reverse().find((r) => r.type === "claim" && r.task === args.task && r.attempt === t.attempt)?.check_items ?? [];
    const done = new Map(l.records.filter((r) => r.type === "check" && r.task === args.task && r.attempt === t.attempt).map((r) => [r.result.id, r.result.result]));
    log({ ...t, check_items: items.map((c) => ({ id: c.id, title: c.title, result: done.get(c.id) ?? null })) });
    return l.problems.length ? 3 : 0;
  }
  log({ problems: l.problems, records: l.records.length, tasks: Object.values(cur) });
  return l.problems.length ? 3 : 0;
}

function doVerify(rootDir) {
  const l = loadLedger(rootDir);
  const problems = [...l.problems];
  if (!l.exists) {
    log({ ok: false, problems });
    return 3;
  }
  const b = checkBaseline(rootDir);
  if (!b.ok) problems.push("BASELINE_MISMATCH");
  let evidence = 0;
  for (const rec of l.records) {
    const list = rec.type === "check" ? rec.result.evidence : [];
    for (const e of list) {
      evidence += 1;
      const abs = path.join(rootDir, e.path);
      if (!fs.existsSync(abs)) problems.push(`EVIDENCE_MISSING:${e.path}`);
      else if (sha256File(abs) !== e.sha256) problems.push(`EVIDENCE_DIGEST_MISMATCH:${e.path}`);
    }
  }
  log({ ok: problems.length === 0, problems, records: l.records.length, evidence_checked: evidence, ledger_sha256: sha256File(ledgerPath(rootDir)) });
  return problems.length ? 3 : 0;
}

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  const args = parseArgs(rest);
  const rootDir = root();
  switch (cmd) {
    case "init":
      return doInit(args, rootDir);
    case "claim":
      return doClaim(args, rootDir);
    case "record":
      return doRecord(args, rootDir);
    case "status":
      return doStatus(args, rootDir);
    case "show":
      return doShow(args, rootDir);
    case "verify":
      return doVerify(rootDir);
    default:
      process.stdout.write("usage: node tools/nk-ledger.mjs <init|claim|record|status|show|verify> [--holder ID ...]\n");
      return 2;
  }
}

const code = path.resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url) ? main() : 0;
if (code !== 0) process.exit(code);
