#!/usr/bin/env node
// Nookrel 自动串行顺序校验器（T006 C01，实施计划第一章第 6 条）。
// 用法：
//   node tools/nk-gate.mjs --task T007 [--mode claim|pass] [--holder ID] [--root DIR]
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { checkBaseline, verifyHolder, sha256, root as defaultRoot } from "./nk-lib.mjs";
import { loadLedger, derive } from "./nk-ledger.mjs";

const args = process.argv.slice(2);
const arg = (name, def = null) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};

const task = arg("task");
const mode = arg("mode", "claim");
const holder = arg("holder", null);
const rootDir = path.resolve(arg("root", defaultRoot()));

if (!task || !/^T\d{3}$/.test(task)) {
  console.log(JSON.stringify({ ok: false, code: "BAD_TASK", problems: [`无效任务编号：${task}`] }));
  process.exit(2);
}
if (!["claim", "pass"].includes(mode)) {
  console.log(JSON.stringify({ ok: false, code: "BAD_MODE", problems: [`无效模式：${mode}`] }));
  process.exit(2);
}

const taskNum = Number(task.slice(1));
const problems = [];
const codes = new Set();
const fail = (code, msg) => {
  codes.add(code);
  problems.push(`${code}: ${msg}`);
};

// 1. Baseline check
const b = checkBaseline(rootDir);
if (!b.ok) {
  fail("BASELINE_MISMATCH", `基线文档摘要或声明不符（prd=${b.docs.prd.matches}, plan=${b.docs.plan.matches}, cross=${b.cross}）`);
}

// 2. Optional lock check
if (holder) {
  const v = verifyHolder(rootDir, holder);
  if (!v.ok) fail("LOCK_INVALID", `执行锁校验失败：${v.code}`);
}

// 3. Ledger integrity + evidence SHA-256 verification
const ledger = loadLedger(rootDir);
if (!ledger.exists) {
  fail("LEDGER_MISSING", "实施台账 Nookrel-Progress.md 不存在");
} else {
  if (ledger.problems.length > 0) {
    for (const p of ledger.problems) fail("LEDGER_INTEGRITY", String(p));
  }
  // 3b. Verify every referenced evidence file exists and matches its recorded SHA-256
  for (const rec of ledger.records) {
    const evs = [
      ...(rec.result?.evidence ?? []),
      ...(rec.summary?.evidence_index ?? []),
    ];
    for (const ev of evs) {
      if (!ev?.path) continue;
      const abs = path.join(rootDir, ev.path);
      if (!fs.existsSync(abs)) {
        fail("MISSING_EVIDENCE", `记录 ${rec.record_id} 引用的证据文件缺失：${ev.path}`);
      } else if (ev.sha256 && sha256(fs.readFileSync(abs)) !== ev.sha256) {
        fail("EVIDENCE_TAMPERED", `记录 ${rec.record_id} 引用的证据摘要不符：${ev.path}`);
      }
    }
  }
  const cur = derive(ledger.records);

  // 4. Contiguous serial ordering: T001..T(N-1) must all be 通过 with 0 missing/failed
  for (let i = 1; i < taskNum; i++) {
    const prevId = `T${String(i).padStart(3, "0")}`;
    const st = cur[prevId];
    if (!st || st.status === "未开始") {
      fail("SKIPPED_TASK", `前置任务 ${prevId} 未开始，禁止跳号领取 ${task}`);
    } else if (st.status !== "通过") {
      fail("PRIOR_NOT_PASSED", `前置任务 ${prevId} 当前状态为 ${st.status}，未通过前不得推进至 ${task}`);
    } else if ((st.checks?.missing?.length ?? 0) > 0 || (st.checks?.failed ?? 0) > 0) {
      fail("PRIOR_INCOMPLETE", `前置任务 ${prevId} 检查项不完整（missing=${st.checks?.missing?.length ?? 0}, failed=${st.checks?.failed ?? 0}）`);
    }
  }

  // 5. Mode-specific state check
  const self = cur[task];
  if (mode === "claim") {
    if (self && (self.status === "进行中" || self.status === "通过")) {
      fail("DUPLICATE_CLAIM", `任务 ${task} 当前已处于 ${self.status}，禁止重复领取`);
    }
  } else if (mode === "pass") {
    if (!self || self.status !== "进行中") {
      fail("NOT_IN_PROGRESS", `任务 ${task} 当前状态为 ${self?.status ?? "未开始"}，不能登记通过`);
    } else if ((self.checks?.missing?.length ?? 0) > 0 || (self.checks?.failed ?? 0) > 0) {
      fail("CHECKS_INCOMPLETE", `任务 ${task} 存在未通过或缺失检查项：${JSON.stringify(self.checks?.missing ?? [])}`);
    }
  }
}

// 6. External conditions due check
const condFile = path.join(rootDir, "app/docs/conditions/external-conditions.json");
if (fs.existsSync(condFile)) {
  const due = spawnSync(process.execPath, [path.resolve("tools/nk-conditions.mjs"), "due", "--task", task], {
    cwd: rootDir,
    env: { ...process.env, NOOKREL_ROOT: rootDir },
    encoding: "utf8",
  });
  if (due.status !== 0) {
    fail("EXTERNAL_CONDITION_DUE", `外部条件到期核对未通过（exit=${due.status}）：${(due.stdout || due.stderr).trim().slice(0, 300)}`);
  }
}

const ok = problems.length === 0;
console.log(JSON.stringify({ ok, task, mode, codes: [...codes], problems }));
process.exit(ok ? 0 : 1);
