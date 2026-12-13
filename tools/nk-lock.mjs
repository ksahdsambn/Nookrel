#!/usr/bin/env node
// Nookrel 唯一执行锁（实施计划第一章第 9 条、会话计划 2.1.4）。
//
//   取得  acquire   --holder ID [--task T001] [--attempt 1]   独占创建，仅锁不存在时成功
//   核验  verify    --holder ID                              未过期且标识一致才返回 0
//   续期  renew     --holder ID                              刷新心跳与到期（每分钟）
//   心跳  heartbeat --holder ID [--max-minutes 1440]         后台循环续期，失锁即非零退出
//   换项  set-task  --holder ID --task T005 --attempt 1
//   接管  takeover  --holder ID --task .. --attempt N --reason 文本
//                   --confirm-old-exited --confirm-jobs-checked
//   释放  release   --holder ID [--note 文本]
//   查看  status                                             只读
//
// 取得靠独占创建；续期、换项、接管、释放都在互斥区内先核验后修改。
// 接管仅针对过期或无效的锁：旧记录原子改名归档后再独占创建新锁。
// 退出码：0 成功；2 用法；4 无锁；5 非持有者或锁已存在；6 已过期；7 记录无效；
//         8 不满足接管前提；9 IO 错误或互斥超时。
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  BASELINE,
  root,
  lockState,
  verifyHolder,
  createLockExclusive,
  replaceLock,
  archiveLock,
  withLockMutex,
  stamp,
  sleep,
  log,
} from "./nk-lib.mjs";

const intervalMs = () => Number(process.env.NOOKREL_LOCK_INTERVAL_MS ?? 60_000);
const ttlMs = () => Number(process.env.NOOKREL_LOCK_TTL_MS ?? 300_000);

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
      log({ ok: false, error: `MISSING_ARG --${n}` });
      process.exit(2);
    }
  }
}

function newRecord(args, rootDir, now = new Date()) {
  const t = stamp(now);
  return {
    schema: "nookrel-execution-lock/1",
    baseline: { date: BASELINE.date, dir: BASELINE.dir, prd_sha256: BASELINE.prd.declared, plan_sha256: BASELINE.plan.declared },
    holder_id: args.holder,
    executor: args.executor ?? process.env.NOOKREL_EXECUTOR ?? "unspecified-executor",
    session: args.session ?? process.env.NOOKREL_SESSION ?? null,
    workspace: path.resolve(rootDir),
    host: os.hostname(),
    task: args.task ?? null,
    attempt: args.attempt === undefined ? null : Number(args.attempt),
    acquired_at: now.toISOString(),
    acquired_at_local: t.local,
    heartbeat_at: now.toISOString(),
    expires_at: new Date(now.getTime() + ttlMs()).toISOString(),
    interval_s: Math.round(intervalMs() / 1000),
    ttl_s: Math.round(ttlMs() / 1000),
    takeover: null,
  };
}

const brief = (s) => ({
  holder_id: s.record ? s.record.holder_id : null,
  task: s.record ? s.record.task : null,
  attempt: s.record ? s.record.attempt : null,
  heartbeat_at: s.record ? s.record.heartbeat_at : null,
  expires_at: s.record ? s.record.expires_at : null,
  expires_in_ms: s.expires_in_ms,
});

const safe = (s) => String(s).replace(/[^A-Za-z0-9_-]/g, "_");

function doVerify(args, rootDir) {
  const v = verifyHolder(rootDir, args.holder);
  log({ ok: v.ok, op: "verify", code: v.code, lock_state: v.state.state, ...brief(v.state) });
  return v.exit;
}

function doAcquire(args, rootDir) {
  const s = lockState(rootDir);
  if (s.state !== "free") {
    log({ ok: false, op: "acquire", code: s.state === "held" ? "ALREADY_HELD" : `LOCK_${s.state.toUpperCase()}`, lock_state: s.state, ...brief(s) });
    return 5;
  }
  const rec = newRecord(args, rootDir);
  if (!createLockExclusive(rootDir, rec)) {
    log({ ok: false, op: "acquire", code: "LOST_RACE", lock_state: lockState(rootDir).state });
    return 5;
  }
  log({ ok: true, op: "acquire", holder_id: rec.holder_id, task: rec.task, attempt: rec.attempt, expires_at: rec.expires_at });
  return 0;
}

// 续期与换项：互斥区内核验持有后整体替换锁记录。
function doRenew(args, rootDir, task, attempt) {
  return withLockMutex(rootDir, () => {
    const now = Date.now();
    const v = verifyHolder(rootDir, args.holder, now);
    if (!v.ok) return { ok: false, ...v };
    const rec = { ...v.state.record, heartbeat_at: new Date(now).toISOString(), expires_at: new Date(now + ttlMs()).toISOString() };
    if (task !== null && task !== undefined) rec.task = task;
    if (attempt !== null && attempt !== undefined) rec.attempt = Number(attempt);
    replaceLock(rootDir, rec);
    return { ok: true, code: "OK", exit: 0, record: rec };
  });
}

// 接管：前提是锁已过期或无效，且调用者确认原执行者已退出、外部作业已核对。
function doTakeover(args, rootDir) {
  need(args, ["holder", "task", "attempt", "reason"]);
  const missing = [];
  if (args["confirm-old-exited"] !== true) missing.push("--confirm-old-exited");
  if (args["confirm-jobs-checked"] !== true) missing.push("--confirm-jobs-checked");
  if (missing.length) {
    log({ ok: false, op: "takeover", code: "PRECONDITION_MISSING", missing });
    return 8;
  }
  return withLockMutex(rootDir, () => {
    const s = lockState(rootDir);
    if (s.state === "held") {
      log({ ok: false, op: "takeover", code: "LOCK_STILL_FRESH", lock_state: s.state, ...brief(s) });
      return 8;
    }
    if (s.state === "free") {
      log({ ok: false, op: "takeover", code: "NOTHING_TO_TAKE_OVER_USE_ACQUIRE" });
      return 8;
    }
    const old = s.record
      ? { holder_id: s.record.holder_id, executor: s.record.executor, task: s.record.task, attempt: s.record.attempt, heartbeat_at: s.record.heartbeat_at, expires_at: s.record.expires_at }
      : { holder_id: null, reason: s.reason };
    const archived = archiveLock(rootDir, "lock-takeover", `${safe(old.holder_id ?? "invalid")}-${safe(args.holder)}`);
    const rec = newRecord(args, rootDir);
    rec.takeover = { from: old, reason: args.reason, archived, confirmed: ["old-executor-exited", "external-jobs-checked"] };
    if (!createLockExclusive(rootDir, rec)) {
      // 旧锁归档后、新锁建立前被其他执行者取得：本次落败，旧记录保留在归档中。
      log({ ok: false, op: "takeover", code: "LOST_RACE", archived });
      return 5;
    }
    log({ ok: true, op: "takeover", holder_id: rec.holder_id, took_over_from: old.holder_id, archived, expires_at: rec.expires_at });
    return 0;
  });
}

function doRelease(args, rootDir) {
  need(args, ["holder"]);
  return withLockMutex(rootDir, () => {
    const v = verifyHolder(rootDir, args.holder);
    if (!v.ok) {
      log({ ok: false, op: "release", code: v.code, lock_state: v.state.state, ...brief(v.state) });
      return v.exit;
    }
    const archived = archiveLock(rootDir, "lock-release", safe(args.holder));
    log({ ok: true, op: "release", holder_id: args.holder, archived, note: args.note ?? null });
    return 0;
  });
}

async function doHeartbeat(args, rootDir) {
  need(args, ["holder"]);
  const interval = Number(args["interval-ms"] ?? intervalMs());
  const maxMs = Number(args["max-minutes"] ?? 1440) * 60_000;
  const started = Date.now();
  log({ ok: true, op: "heartbeat-start", holder_id: args.holder, pid: process.pid, interval_ms: interval, max_minutes: maxMs / 60_000 });
  let renewals = 0;
  for (;;) {
    const r = doRenew(args, rootDir, null, null);
    if (!r.ok) {
      log({ ok: false, op: "heartbeat-stop", code: r.code, renewals, elapsed_s: Math.round((Date.now() - started) / 1000) });
      return r.exit;
    }
    renewals++;
    if (Date.now() - started >= maxMs) {
      log({ ok: true, op: "heartbeat-max-lifetime", renewals, expires_at: r.record.expires_at });
      return 0;
    }
    await sleep(interval);
  }
}

function doStatus(rootDir) {
  const s = lockState(rootDir);
  log({ op: "status", lock_state: s.state, reason: s.reason ?? null, ...brief(s), record: s.record ?? null });
  return 0;
}

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  const args = parseArgs(rest);
  const rootDir = root();
  switch (cmd) {
    case "status":
      return doStatus(rootDir);
    case "verify":
      need(args, ["holder"]);
      return doVerify(args, rootDir);
    case "acquire":
      need(args, ["holder"]);
      return doAcquire(args, rootDir);
    case "renew": {
      need(args, ["holder"]);
      const r = doRenew(args, rootDir, null, null);
      log({ ok: r.ok, op: "renew", code: r.code, ...(r.record ? { expires_at: r.record.expires_at } : {}) });
      return r.exit;
    }
    case "heartbeat":
      return doHeartbeat(args, rootDir);
    case "set-task": {
      need(args, ["holder", "task", "attempt"]);
      const r = doRenew(args, rootDir, args.task, args.attempt);
      log({ ok: r.ok, op: "set-task", code: r.code, ...(r.record ? { task: r.record.task, attempt: r.record.attempt, expires_at: r.record.expires_at } : {}) });
      return r.exit;
    }
    case "takeover":
      return doTakeover(args, rootDir);
    case "release":
      return doRelease(args, rootDir);
    default:
      process.stdout.write(
        "usage: node tools/nk-lock.mjs <status|verify|acquire|renew|heartbeat|set-task|takeover|release> [--holder ID ...]\n",
      );
      return 2;
  }
}

let result;
try {
  result = main();
} catch (e) {
  log({ ok: false, error: String(e && e.stack ? e.stack : e) });
  process.exit(9);
}
if (result && typeof result.then === "function") {
  result.then(
    (code) => process.exit(code),
    (e) => {
      log({ ok: false, error: String(e && e.stack ? e.stack : e) });
      process.exit(9);
    },
  );
} else if (result !== 0) {
  process.exit(result);
}
