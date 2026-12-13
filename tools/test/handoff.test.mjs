// 交接文件工具测试：只有持锁者能写入；快照与入口一致；台账、工作区、追踪表或证据变化后
// verify 必须失败；含秘密样式的说明被拒且不替换入口。全部在隔离的临时根目录内运行。
//
//   node --test tools/test/
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { BASELINE, LOCK_FILE, LEDGER_FILE, TRACE_FILE, HANDOFF_FILE, sha256File } from "../nk-lib.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const TOOLS = path.resolve(HERE, "..");
const REAL_ROOT = path.resolve(TOOLS, "..");
const LOCK_TOOL = path.join(TOOLS, "nk-lock.mjs");
const LEDGER_TOOL = path.join(TOOLS, "nk-ledger.mjs");
const TRACE_TOOL = path.join(TOOLS, "nk-trace.mjs");
const HANDOFF_TOOL = path.join(TOOLS, "nk-handoff.mjs");
const SNAP_DIR = path.join("evidence", BASELINE.dir, "handoff");
const SNAP_POSIX = `evidence/${BASELINE.dir}/handoff/`;

const envFor = (rootDir) => ({ ...process.env, NOOKREL_ROOT: rootDir, NOOKREL_EXECUTOR: "test-executor", NOOKREL_SESSION: "test" });

// 运行一次工具命令并解析其首行 JSON 输出。
function run(tool, rootDir, argv) {
  const r = spawnSync(process.execPath, [tool, ...argv], { encoding: "utf8", env: envFor(rootDir) });
  const line = r.stdout.split("\n").find((l) => l.startsWith("{"));
  return { code: r.status, json: line ? JSON.parse(line) : null, stderr: r.stderr };
}

function mkRoot(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "nookrel-handoff-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  for (const f of [BASELINE.prd.file, BASELINE.plan.file]) fs.copyFileSync(path.join(REAL_ROOT, f), path.join(dir, f));
  return dir;
}

const ITEM = (id) => ({ id, title: `检查项${id}`, precondition: "前置", sample: "合成样本", step: "步骤", expected: "期望", fail_if: "失败条件" });

// 建账并让 T001 通过：领取、C01 留证、登记通过。
function passT001(rootDir, holder) {
  const spec = path.join(rootDir, "spec.json");
  fs.writeFileSync(spec, JSON.stringify({ task: "T001", attempt: 1, requirement: "合成需求", check_items: [ITEM("C01")] }));
  assert.equal(run(LEDGER_TOOL, rootDir, ["claim", "--holder", holder, "--spec", spec]).code, 0);
  const ev = path.join(rootDir, "ev.txt");
  fs.writeFileSync(ev, "evidence\n");
  const res = path.join(rootDir, "res.json");
  fs.writeFileSync(res, JSON.stringify({ task: "T001", attempt: 1, env: "isolated", results: [{ id: "C01", result: "通过", actual: "实测通过", evidence: [{ src: ev, name: "ev.txt" }] }] }));
  assert.equal(run(LEDGER_TOOL, rootDir, ["record", "--holder", holder, "--results", res]).code, 0);
  assert.equal(run(LEDGER_TOOL, rootDir, ["status", "--holder", holder, "--task", "T001", "--status", "通过", "--summary", res]).code, 0);
}

// 说明文件放在根目录之外，避免它自身改变待记录的工作区摘要。
function notes(t, extra = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "nookrel-notes-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, "notes.json");
  fs.writeFileSync(
    file,
    JSON.stringify({
      next_action: "领取下一项",
      dispatch: { result: "续跑或回退", basis: "合成依据", next_start: "从首个未通过项继续" },
      entries: [{ name: "示例入口", command: "node example.mjs", expected: "退出 0" }],
      external: { not_applicable: ["合成环境无外部服务"] },
      recovery: { read_from: ["台账"], steps: ["重新加锁"] },
      ...extra,
    }),
  );
  return file;
}

const readHandoff = (rootDir) => fs.readFileSync(path.join(rootDir, HANDOFF_FILE), "utf8");
const snapshots = (rootDir) => fs.readdirSync(path.join(rootDir, SNAP_DIR)).filter((n) => n.endsWith(".md")).sort();

test("持锁写入：入口与快照一致，verify 通过；入口被改、台账前进、工作区变化后 verify 失败", (t) => {
  const r = mkRoot(t);
  const H = "H-handoff";
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", H, "--task", "T001", "--attempt", "1"]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", H]).code, 0);
  passT001(r, H);
  assert.equal(run(TRACE_TOOL, r, ["render"]).code, 0);
  assert.equal(run(TRACE_TOOL, r, ["verify"]).code, 0);

  const n = notes(t);
  const w = run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n, "--reason", "合成原因"]);
  assert.equal(w.code, 0);
  assert.equal(w.json.snapshot_matches, true);
  assert.equal(w.json.ledger_last_record_id, "REC-T001-0003");
  const md = readHandoff(r);
  for (const s of ["身份与版本", "进度边界", "工作区", "验证", "外部状态", "待办与风险", "恢复核验", "调度结果", "历次交接索引"]) {
    assert.ok(md.includes(`\n## ${s}\n`), `缺少小节 ${s}`);
  }
  assert.ok(md.includes("T001：通过@1，检查项 1/1 通过"));
  assert.ok(md.includes("合成原因") && md.includes("| 续跑或回退 |"));
  assert.equal(snapshots(r).length, 1);
  assert.equal(sha256File(path.join(r, SNAP_DIR, snapshots(r)[0])), sha256File(path.join(r, HANDOFF_FILE)));

  const v = run(HANDOFF_TOOL, r, ["verify"]);
  assert.equal(v.code, 0);
  assert.equal(v.json.first_unpassed, "T002");
  assert.equal(v.json.dispatch, "续跑或回退");

  // 入口被改动：与快照不一致。
  fs.appendFileSync(path.join(r, HANDOFF_FILE), "\n篡改\n");
  const tampered = run(HANDOFF_TOOL, r, ["verify"]);
  assert.equal(tampered.code, 3);
  assert.ok(tampered.json.problems.includes("ROOT_DIFFERS_FROM_SNAPSHOT"));

  // 重新写入恢复一致，旧副本保留、索引累加。
  const w2 = run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n]);
  assert.equal(w2.code, 0);
  assert.equal(snapshots(r).length, 2);
  const indexRows = readHandoff(r).split("\n").filter((l) => l.startsWith("| 20") && l.includes(SNAP_POSIX));
  assert.equal(indexRows.length, 2);
  assert.equal(run(HANDOFF_TOOL, r, ["verify"]).code, 0);

  // 工作区新增文件：摘要变化。
  fs.mkdirSync(path.join(r, "app"));
  fs.writeFileSync(path.join(r, "app", "new.txt"), "new\n");
  const moved = run(HANDOFF_TOOL, r, ["verify"]);
  assert.equal(moved.code, 3);
  assert.ok(moved.json.problems.includes("WORKSPACE_CHANGED"));
  assert.equal(run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n]).code, 0);
  assert.equal(run(HANDOFF_TOOL, r, ["verify"]).code, 0);

  // 台账前进（领取 T002）：快照过期。
  const spec = path.join(r, "spec.json");
  fs.writeFileSync(spec, JSON.stringify({ task: "T002", attempt: 1, requirement: "合成需求", check_items: [ITEM("C01")] }));
  assert.equal(run(LEDGER_TOOL, r, ["claim", "--holder", H, "--spec", spec]).code, 0);
  const advanced = run(HANDOFF_TOOL, r, ["verify"]);
  assert.equal(advanced.code, 3);
  assert.ok(advanced.json.problems.includes("LEDGER_ADVANCED:REC-T001-0003->REC-T002-0004"));

  // 释放锁之后仍可核对，但不能再写；台账状态变化后须先重新生成追踪表，交接才允许写入。
  const staleTrace = run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n]);
  assert.equal(staleTrace.code, 3);
  assert.deepEqual(staleTrace.json.problems, ["TRACE_VERIFY_FAILED"]);
  assert.equal(run(TRACE_TOOL, r, ["render"]).code, 0);
  const w3 = run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n]);
  assert.equal(w3.code, 0);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", H]).code, 0);
  assert.equal(run(HANDOFF_TOOL, r, ["verify"]).code, 0);
  assert.equal(fs.existsSync(path.join(r, LOCK_FILE)), false);
});

test("写入被拒：无锁、他人持锁、说明缺失或调度结果无效、含秘密样式；被拒时不替换入口", (t) => {
  const r = mkRoot(t);
  const H = "H-owner";
  const n = notes(t);
  const free = run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n]);
  assert.equal(free.code, 4);
  assert.equal(free.json.code, "NOT_HOLDING");
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", H, "--task", "T001", "--attempt", "1"]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", H]).code, 0);
  passT001(r, H);
  assert.equal(run(TRACE_TOOL, r, ["render"]).code, 0);
  const other = run(HANDOFF_TOOL, r, ["write", "--holder", "H-other", "--notes", n]);
  assert.equal(other.code, 5);
  assert.equal(run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", path.join(r, "nope.json")]).code, 2);
  assert.equal(run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", notes(t, { dispatch: { result: "随便继续" } })]).code, 2);
  assert.equal(run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", notes(t, { pending: ["口令 password=hunter2244 已记录"] })]).code, 3);
  assert.equal(fs.existsSync(path.join(r, HANDOFF_FILE)), false);
  assert.equal(fs.existsSync(path.join(r, SNAP_DIR)), false);

  // 追踪表过期时同样拒绝写入：改动追踪表使其与台账状态不一致。
  fs.appendFileSync(path.join(r, TRACE_FILE), "\n<!-- 过期 -->\n");
  const stale = run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n]);
  assert.equal(stale.code, 3);
  assert.deepEqual(stale.json.problems, ["TRACE_VERIFY_FAILED"]);
  assert.equal(fs.existsSync(path.join(r, HANDOFF_FILE)), false);
  assert.equal(run(TRACE_TOOL, r, ["render"]).code, 0);
  assert.equal(run(HANDOFF_TOOL, r, ["write", "--holder", H, "--notes", n]).code, 0);
  assert.ok(readHandoff(r).includes(sha256File(path.join(r, LEDGER_FILE))));
  assert.ok(readHandoff(r).includes(sha256File(path.join(r, TRACE_FILE))));
});
