// Nookrel 执行协议公共库：基线、摘要、时间、锁状态、工作区版本。
// 供 tools/nk-*.mjs 使用；零依赖，Node 22+。
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";

export const BASELINE = Object.freeze({
  date: "2026-12-13",
  dir: "baseline-2026-12-13",
  prd: {
    file: "Nookrel-PRD.md",
    declared: "12F21B9862AB9BB51E3B0C0FC993E642F5C7BC4FB441ACB967C62D30D9663A66",
  },
  plan: {
    file: "Nookrel-Implementation-Plan.md",
    declared: "F3EA38C49BB6D53EEDA9E975DE4087E75FCBF19DCC7D6A3CF83E9398B2C63D78",
  },
  sessionPlan: "Nookrel-Session-Plan.md",
  taskCount: 195,
  prdSections: 16,
  acceptanceCount: 28,
});

export const LOCK_FILE = "Nookrel-Execution.lock";
export const LEDGER_FILE = "Nookrel-Progress.md";
export const TRACE_FILE = "Nookrel-Traceability.md";
export const HANDOFF_FILE = "Nookrel-Handoff.md";
export const EVIDENCE_DIR = "evidence";
export const SCRATCH_DIR = ".nk-work";
export const IMPLEMENTATION_DIR = "app";

// 工作区摘要排除的记录与产物目录（会话计划第 3 节：锁、台账和报告分别校验）。
export const VOLATILE_FILES = new Set([LOCK_FILE, LEDGER_FILE, TRACE_FILE, HANDOFF_FILE]);
export const VOLATILE_DIRS = new Set([EVIDENCE_DIR, SCRATCH_DIR, ".git"]);
export const BUILD_OUTPUT_DIRS = new Set([
  "target",
  "node_modules",
  "dist",
  ".svelte-kit",
  "playwright-report",
  "test-results",
]);

// 工作区根目录：默认为本文件的上级，测试用 NOOKREL_ROOT 指向隔离目录。
export function root() {
  const env = process.env.NOOKREL_ROOT;
  if (env) return path.resolve(env);
  return path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
}

export const toPosix = (p) => p.split(path.sep).join("/");
export const sha256 = (buf) => crypto.createHash("sha256").update(buf).digest("hex").toUpperCase();
export const sha256File = (file) => sha256(fs.readFileSync(file));

// 基线口径：UTF-8 无字节序标记、换行统一为 LF、保留末尾换行。
export function lfNormalized(file) {
  let b = fs.readFileSync(file);
  if (b.length >= 3 && b[0] === 0xef && b[1] === 0xbb && b[2] === 0xbf) b = b.subarray(3);
  let text = new TextDecoder("utf-8", { fatal: true }).decode(b);
  text = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  return Buffer.from(text, "utf8");
}

export function describeDoc(file, declared) {
  const item = { file: toPosix(path.basename(file)), declared };
  try {
    const raw = fs.readFileSync(file);
    item.bytes = raw.length;
    item.raw_sha256 = sha256(raw);
    item.has_bom = raw.length >= 3 && raw[0] === 0xef && raw[1] === 0xbb && raw[2] === 0xbf;
    item.cr_bytes = raw.reduce((n, x) => n + (x === 13 ? 1 : 0), 0);
    item.ends_with_newline = raw.length > 0 && raw[raw.length - 1] === 0x0a;
    const norm = lfNormalized(file);
    item.sha256 = sha256(norm);
    item.normalized_bytes = norm.length;
    item.raw_equals_normalized = item.sha256 === item.raw_sha256;
    item.matches = item.sha256 === declared && !item.has_bom && item.ends_with_newline;
    if (!item.matches) item.reason = "DIGEST_MISMATCH";
  } catch (e) {
    item.matches = false;
    item.reason = e.code === "ENOENT" ? "MISSING" : "NOT_UTF8_OR_UNREADABLE";
    item.error = String(e.message || e);
  }
  return item;
}

// 两份基线文档的摘要核对；任一不符即不可领取。
export function checkBaseline(rootDir) {
  const docs = {
    prd: describeDoc(path.join(rootDir, BASELINE.prd.file), BASELINE.prd.declared),
    plan: describeDoc(path.join(rootDir, BASELINE.plan.file), BASELINE.plan.declared),
  };
  let cross = "OK";
  try {
    const planText = lfNormalized(path.join(rootDir, BASELINE.plan.file)).toString("utf8");
    if (!planText.includes(BASELINE.prd.declared)) cross = "PLAN_DOES_NOT_DECLARE_PRD_DIGEST";
    else if (!docs.prd.matches) cross = "PRD_DIGEST_DIFFERS_FROM_PLAN_DECLARATION";
  } catch {
    cross = "PLAN_UNREADABLE";
  }
  const sessionPlan = path.join(rootDir, BASELINE.sessionPlan);
  if (fs.existsSync(sessionPlan)) docs.sessionPlan = describeDoc(sessionPlan, null);
  const ok = docs.prd.matches && docs.plan.matches && cross === "OK";
  return { ok, docs, cross };
}

export function stamp(d = new Date()) {
  const p = (n) => String(n).padStart(2, "0");
  const m = -d.getTimezoneOffset();
  const sign = m >= 0 ? "+" : "-";
  const am = Math.abs(m);
  return {
    utc: d.toISOString(),
    local: `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}${sign}${p(Math.floor(am / 60))}:${p(am % 60)}`,
  };
}

export const sleepSync = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export function gitState(rootDir) {
  const run = (args) => {
    try {
      return execFileSync("git", args, {
        cwd: rootDir,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      }).trimEnd();
    } catch {
      return null;
    }
  };
  const head = run(["rev-parse", "HEAD"]);
  if (head === null) return { is_repo: false };
  const entries = [];
  // 关闭路径转义：否则含中文的文件名在状态输出里带引号与八进制转义，逐个文件匹配不上，会被误标成已提交。
  const status = run(["-c", "core.quotepath=false", "status", "--porcelain=v1", "--untracked-files=all"]);
  if (status) {
    for (const line of status.split("\n")) {
      if (line.length < 4) continue;
      const p = line.slice(3);
      // 瞬时写锁与执行锁不进入输入版本快照。
      if (p.startsWith(".Nookrel-") || p === LOCK_FILE) continue;
      entries.push({ state: line.slice(0, 2).trim(), path: p });
    }
  }
  return { is_repo: true, head, branch: run(["rev-parse", "--abbrev-ref", "HEAD"]), changes: entries };
}

// 工作区摘要：除记录文件、证据、暂存与构建产物之外的全部文件。
export function workspaceDigest(rootDir) {
  const files = [];
  const walk = (rel) => {
    const abs = rel ? path.join(rootDir, rel) : rootDir;
    for (const ent of fs.readdirSync(abs, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
      const child = rel ? `${rel}/${ent.name}` : ent.name;
      if (ent.isDirectory()) {
        if (VOLATILE_DIRS.has(child) || BUILD_OUTPUT_DIRS.has(ent.name)) continue;
        walk(child);
      } else if (ent.isFile()) {
        if (VOLATILE_FILES.has(child) || ent.name.startsWith(".Nookrel-")) continue;
        files.push(child);
      }
    }
  };
  walk("");
  const h = crypto.createHash("sha256");
  for (const rel of files) h.update(rel + "\0" + sha256File(path.join(rootDir, rel)) + "\n");
  return { digest: h.digest("hex").toUpperCase(), file_count: files.length, files };
}

export function inputVersion(rootDir) {
  const g = gitState(rootDir);
  const w = workspaceDigest(rootDir);
  return { git: g, workspace_digest: w.digest, workspace_file_count: w.file_count, workspace_files: w.files };
}

const RECORD_FIELDS = [
  "schema",
  "baseline",
  "holder_id",
  "executor",
  "host",
  "acquired_at",
  "heartbeat_at",
  "expires_at",
  "interval_s",
  "ttl_s",
];

// 读取锁：独占创建到写完之间可能读到空文件或半截内容，改名期间也可能短暂失败，
// 均有界重读后再判定。返回 free / ok / invalid / io-error。
export function readLock(rootDir) {
  const file = path.join(rootDir, LOCK_FILE);
  let lastErr = null;
  for (let i = 0; i < 8; i++) {
    try {
      const text = fs.readFileSync(file, "utf8");
      let rec;
      try {
        rec = JSON.parse(text);
      } catch (e) {
        lastErr = e;
        sleepSync(20);
        continue;
      }
      const missing = RECORD_FIELDS.filter((k) => !(k in rec));
      if (rec.schema !== "nookrel-execution-lock/1") return { state: "invalid", file, reason: "SCHEMA", record: rec };
      if (missing.length) return { state: "invalid", file, reason: "MISSING_FIELDS", missing, record: rec };
      if (!Number.isFinite(Date.parse(rec.expires_at)) || !Number.isFinite(Date.parse(rec.heartbeat_at))) {
        return { state: "invalid", file, reason: "BAD_TIME", record: rec };
      }
      return { state: "ok", file, record: rec };
    } catch (e) {
      lastErr = e;
      if (e.code === "ENOENT") return { state: "free", file, reason: "LOCK_FREE" };
      sleepSync(20);
    }
  }
  if (lastErr instanceof SyntaxError) return { state: "invalid", file, reason: "JSON_PARSE", error: String(lastErr.message) };
  return { state: "io-error", file, reason: String(lastErr && lastErr.message ? lastErr.message : lastErr) };
}

// held：未到期；stale：心跳过期（仅允许调查）；其余见 readLock。
export function lockState(rootDir, now = Date.now()) {
  const r = readLock(rootDir);
  if (r.state !== "ok") return r;
  const expires = Date.parse(r.record.expires_at);
  return {
    state: now < expires ? "held" : "stale",
    file: r.file,
    record: r.record,
    now,
    expires_in_ms: expires - now,
    age_since_heartbeat_ms: now - Date.parse(r.record.heartbeat_at),
  };
}

// 只有“未过期且持有标识一致”才算持有执行权。
export function verifyHolder(rootDir, holderId, now = Date.now()) {
  const s = lockState(rootDir, now);
  if (s.state === "free") return { ok: false, code: "LOCK_FREE", exit: 4, state: s };
  if (s.state === "invalid" || s.state === "io-error") return { ok: false, code: "LOCK_INVALID", exit: 7, state: s };
  if (s.record.holder_id !== holderId) return { ok: false, code: "HOLDER_MISMATCH", exit: 5, state: s };
  if (s.state === "stale") return { ok: false, code: "LOCK_EXPIRED", exit: 6, state: s };
  return { ok: true, code: "OK", exit: 0, state: s };
}

// 锁内容整体替换：同目录临时文件写满并落盘后原子改名。
export function replaceLock(rootDir, rec) {
  const file = path.join(rootDir, LOCK_FILE);
  const tmp = path.join(rootDir, `.Nookrel-Execution.lock.${process.pid}.${crypto.randomBytes(4).toString("hex")}.tmp`);
  const text = JSON.stringify(rec, null, 2) + "\n";
  try {
    for (let attempt = 0; ; attempt++) {
      let fd;
      try {
        fd = fs.openSync(tmp, "w");
        fs.writeFileSync(fd, text);
        fs.fsyncSync(fd);
        fs.closeSync(fd);
        fd = undefined;
        fs.renameSync(tmp, file);
        return;
      } catch (e) {
        if (fd !== undefined) {
          try {
            fs.closeSync(fd);
          } catch {
            /* 已关闭 */
          }
        }
        const transient = ["EPERM", "EACCES", "EBUSY", "ENOTEMPTY", "EEXIST"].includes(e.code);
        if (transient && attempt < 12) {
          sleepSync(25);
          continue;
        }
        throw e;
      }
    }
  } finally {
    try {
      fs.unlinkSync(tmp);
    } catch {
      /* 改名成功后临时文件已不存在 */
    }
  }
}

// 独占创建：仅当锁不存在时成功，是唯一取得入口。
export function createLockExclusive(rootDir, rec) {
  try {
    fs.writeFileSync(path.join(rootDir, LOCK_FILE), JSON.stringify(rec, null, 2) + "\n", { flag: "wx" });
    return true;
  } catch (e) {
    if (e.code === "EEXIST") return false;
    throw e;
  }
}

// 锁变更互斥区：续期、换项、接管、释放都在这里完成“核验后修改”。
// 互斥目录以原子 mkdir 取得，保证核验与修改之间不会被其他写者插入
// （例如把对方正在创建的锁误当作过期锁改名归档）。
// 持有者崩溃遗留的互斥目录超过 60 秒后可被清理；临界区仅数毫秒。
export function withLockMutex(rootDir, fn) {
  const dir = path.join(rootDir, ".Nookrel-Execution.mutex");
  const deadline = Date.now() + 10_000;
  for (;;) {
    try {
      fs.mkdirSync(dir);
      break;
    } catch (e) {
      if (e.code !== "EEXIST") throw e;
      let gone = false;
      try {
        if (Date.now() - fs.statSync(dir).mtimeMs > 60_000) {
          const stale = `${dir}.stale-${process.pid}-${crypto.randomBytes(3).toString("hex")}`;
          fs.renameSync(dir, stale);
          fs.rmSync(stale, { recursive: true, force: true });
          gone = true;
        }
      } catch (e2) {
        if (e2.code === "ENOENT") gone = true;
        else if (!["EPERM", "EACCES", "EBUSY", "ENOTEMPTY"].includes(e2.code)) throw e2;
      }
      if (!gone && Date.now() > deadline) {
        throw Object.assign(new Error("LOCK_MUTEX_TIMEOUT"), { code: "LOCK_MUTEX_TIMEOUT" });
      }
      sleepSync(5);
    }
  }
  try {
    return fn();
  } finally {
    try {
      fs.rmdirSync(dir);
    } catch {
      /* 已移除 */
    }
  }
}

// 归档锁记录（接管、释放）：原子改名到证据目录的 governance 子目录，原文字节不变。
export function archiveLock(rootDir, kind, suffix) {
  const dir = path.join(rootDir, EVIDENCE_DIR, BASELINE.dir, "governance");
  fs.mkdirSync(dir, { recursive: true });
  const dest = path.join(dir, `${kind}-${stamp().utc.replace(/[-:]/g, "").replace(/\.\d{3}Z$/, "Z")}-${suffix}.json`);
  fs.renameSync(path.join(rootDir, LOCK_FILE), dest);
  return toPosix(path.relative(rootDir, dest));
}

export const log = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");
