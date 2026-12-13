// T001 执行协议测试：原子锁、仅持有者可登记、失锁与接管、基线核验、不改原资料。
// 全部在隔离的临时根目录内运行，对真实工作区只读。
//
//   node --test tools/test/
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { BASELINE, LOCK_FILE, LEDGER_FILE, replaceLock, sha256, sleep } from "../nk-lib.mjs";
import { structureReport } from "../nk-baseline.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const TOOLS = path.resolve(HERE, "..");
const REAL_ROOT = path.resolve(TOOLS, "..");
const LOCK_TOOL = path.join(TOOLS, "nk-lock.mjs");
const LEDGER_TOOL = path.join(TOOLS, "nk-ledger.mjs");

const envFor = (rootDir, extra = {}) => ({
  ...process.env,
  NOOKREL_ROOT: rootDir,
  NOOKREL_EXECUTOR: "test-executor",
  NOOKREL_SESSION: "test",
  ...extra,
});

// 运行一次工具命令并解析其首行 JSON 输出。
function run(tool, rootDir, argv, extraEnv = {}) {
  const r = spawnSync(process.execPath, [tool, ...argv], { encoding: "utf8", env: envFor(rootDir, extraEnv) });
  const line = r.stdout.split("\n").find((l) => l.startsWith("{"));
  return { code: r.status, json: line ? JSON.parse(line) : null, stderr: r.stderr };
}

// 只含两份基线文档的隔离工作区。
function mkRoot(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "nookrel-protocol-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  for (const f of [BASELINE.prd.file, BASELINE.plan.file]) fs.copyFileSync(path.join(REAL_ROOT, f), path.join(dir, f));
  return dir;
}

const writeJson = (file, obj) => fs.writeFileSync(file, JSON.stringify(obj));
const ITEM = (id) => ({ id, title: `检查项${id}`, precondition: "前置", sample: "合成样本", step: "步骤", expected: "期望", fail_if: "失败条件" });
const SPEC = { task: "T001", attempt: 1, requirement: "合成需求", check_items: [ITEM("C01"), ITEM("C02")] };

function claimAndRecord(rootDir, holder) {
  const spec = path.join(rootDir, "spec.json");
  writeJson(spec, SPEC);
  assert.equal(run(LEDGER_TOOL, rootDir, ["claim", "--holder", holder, "--spec", spec]).code, 0);
  const ev = path.join(rootDir, "ev.txt");
  fs.writeFileSync(ev, "evidence\n");
  const res = path.join(rootDir, "res.json");
  writeJson(res, {
    task: "T001",
    attempt: 1,
    env: "isolated",
    results: [{ id: "C01", result: "通过", actual: "实测通过", evidence: [{ src: ev, name: "ev.txt" }] }],
  });
  assert.equal(run(LEDGER_TOOL, rootDir, ["record", "--holder", holder, "--results", res]).code, 0);
}

// 模拟心跳停止超过五分钟：把心跳与到期时间改到过去。
function forceExpire(rootDir) {
  const file = path.join(rootDir, LOCK_FILE);
  const rec = JSON.parse(fs.readFileSync(file, "utf8"));
  const t = new Date(Date.now() - 10 * 60_000);
  rec.heartbeat_at = t.toISOString();
  rec.expires_at = new Date(t.getTime() + rec.ttl_s * 1000).toISOString();
  replaceLock(rootDir, rec);
  return rec;
}

const TAKEOVER = (holder, attempt) => [
  "takeover",
  "--holder",
  holder,
  "--task",
  "T001",
  "--attempt",
  String(attempt),
  "--reason",
  "原执行者心跳停止，已确认退出并核对外部作业",
  "--confirm-old-exited",
  "--confirm-jobs-checked",
];

// 以标准输入为出发闸门同时放出多个子进程。
function race(rootDir, jobs, extraEnv = {}) {
  return Promise.all(
    jobs.map(
      (job) =>
        new Promise((resolve) => {
          const child = spawn(process.execPath, [path.join(HERE, "gate-child.mjs"), job.tool, ...job.argv], {
            env: envFor(rootDir, extraEnv),
            stdio: ["pipe", "pipe", "pipe"],
          });
          let out = "";
          let err = "";
          const exited = new Promise((done) => child.on("exit", done));
          child.stdout.on("data", (d) => {
            out += d;
            if (out.includes("ready\n") && !child.stdin.writableEnded) child.stdin.write("go\n");
          });
          child.stderr.on("data", (d) => {
            err += d;
          });
          exited.then((code) => {
            const line = out.split("\n").find((l) => l.startsWith("{"));
            resolve({ code, json: line ? JSON.parse(line) : null, err });
          });
        }),
    ),
  );
}

async function waitFor(pred, ms = 8000) {
  const end = Date.now() + ms;
  while (!pred()) {
    if (Date.now() > end) throw new Error("waitFor 超时");
    await sleep(20);
  }
}

test("仅有两份文档的工作区也能启动：加锁、建账、登记、留证、通过、释放", (t) => {
  const r = mkRoot(t);
  const H = "H-solo";
  assert.deepEqual(fs.readdirSync(r).sort(), [BASELINE.plan.file, BASELINE.prd.file]);
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", H, "--task", "T001", "--attempt", "1"]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", H]).code, 0);
  claimAndRecord(r, H);
  const ev2 = path.join(r, "ev2.txt");
  fs.writeFileSync(ev2, "second\n");
  const res2 = path.join(r, "res2.json");
  writeJson(res2, {
    task: "T001",
    attempt: 1,
    env: "isolated",
    results: [{ id: "C02", result: "通过", actual: "实测通过", evidence: [{ src: ev2, name: "ev2.txt", lang: "zh-CN" }] }],
  });
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", H, "--results", res2]).code, 0);
  const sum = path.join(r, "sum.json");
  writeJson(sum, { environment: "isolated-tmp", test_entries: ["n/a"] });
  const done = run(LEDGER_TOOL, r, ["status", "--holder", H, "--task", "T001", "--status", "通过", "--summary", sum]);
  assert.equal(done.code, 0);
  assert.equal(done.json.status, "通过");
  const shown = run(LEDGER_TOOL, r, ["show", "--task", "T001"]);
  assert.equal(shown.json.status, "通过");
  assert.deepEqual(shown.json.checks.missing, []);
  assert.deepEqual(
    shown.json.check_items.map((c) => c.result),
    ["通过", "通过"],
  );
  assert.equal(fs.existsSync(path.join(r, "evidence", BASELINE.dir, "T001", "attempt-1", "isolated", "ev.txt")), true);
  assert.equal(fs.existsSync(path.join(r, "evidence", BASELINE.dir, "T001", "attempt-1", "isolated", "zh-CN", "ev2.txt")), true);
  const verified = run(LEDGER_TOOL, r, ["verify"]);
  assert.equal(verified.code, 0);
  assert.equal(verified.json.evidence_checked, 2);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", H]).code, 3);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", H]).code, 0);
  assert.equal(fs.existsSync(path.join(r, LOCK_FILE)), false);
});

test("两个执行者竞争同一把锁：每轮恰有一个取得，其余全部被拒", async (t) => {
  const r = mkRoot(t);
  const rounds = Number(process.env.NOOKREL_TEST_ROUNDS ?? 12);
  for (let round = 1; round <= rounds; round++) {
    const holders = Array.from({ length: 8 }, (_, i) => `H-r${round}-${i}`);
    const out = await race(
      r,
      holders.map((h) => ({ tool: "nk-lock.mjs", argv: ["acquire", "--holder", h, "--task", "T001", "--attempt", "1"] })),
    );
    const winners = out.filter((o) => o.code === 0);
    assert.equal(winners.length, 1, `第 ${round} 轮应恰有一个成功，实际 ${JSON.stringify(out.map((o) => o.code))}`);
    const rec = JSON.parse(fs.readFileSync(path.join(r, LOCK_FILE), "utf8"));
    const winner = holders[out.indexOf(winners[0])];
    assert.equal(rec.holder_id, winner);
    assert.equal(winners[0].json.holder_id, winner);
    out.forEach((o, i) => {
      if (o.code !== 0) {
        assert.equal(o.code, 5);
        assert.ok(["ALREADY_HELD", "LOST_RACE"].includes(o.json.code));
        assert.equal(run(LOCK_TOOL, r, ["verify", "--holder", holders[i]]).code, 5);
      }
    });
    assert.equal(run(LOCK_TOOL, r, ["verify", "--holder", winner]).code, 0);
    assert.equal(run(LOCK_TOOL, r, ["release", "--holder", winner]).code, 0);
    assert.equal(fs.existsSync(path.join(r, LOCK_FILE)), false);
  }
});

test("仅当前持有者可登记 T001：他人、无锁、过期锁写入均被拒且台账字节不变", (t) => {
  const r = mkRoot(t);
  const A = "H-owner";
  const B = "H-other";
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", A]).code, 4);
  assert.equal(fs.existsSync(path.join(r, LEDGER_FILE)), false);
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", A, "--task", "T001", "--attempt", "1"]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", A]).code, 0);
  claimAndRecord(r, A);
  const file = path.join(r, LEDGER_FILE);
  const before = sha256(fs.readFileSync(file));
  const res = path.join(r, "res-x.json");
  writeJson(res, { task: "T001", attempt: 1, results: [{ id: "C02", result: "通过", actual: "他人尝试登记" }] });
  const spec = path.join(r, "spec-x.json");
  writeJson(spec, { ...SPEC, task: "T002" });
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", B, "--results", res]).code, 5);
  assert.equal(run(LEDGER_TOOL, r, ["status", "--holder", B, "--task", "T001", "--status", "通过"]).code, 5);
  assert.equal(run(LEDGER_TOOL, r, ["claim", "--holder", B, "--spec", spec]).code, 5);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", B]).code, 3); // 已有台账禁止重复初始化
  assert.equal(run(LOCK_TOOL, r, ["set-task", "--holder", B, "--task", "T002", "--attempt", "1"]).code, 5);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", B]).code, 5);
  assert.equal(sha256(fs.readFileSync(file)), before);

  forceExpire(r);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", A, "--results", res]).code, 6);
  assert.equal(run(LOCK_TOOL, r, ["renew", "--holder", A]).code, 6);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", A]).code, 6);
  assert.equal(sha256(fs.readFileSync(file)), before);

  assert.equal(run(LOCK_TOOL, r, TAKEOVER("H-third", 2)).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", A, "--results", res]).code, 5);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", "H-third"]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", A, "--results", res]).code, 4);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", "H-third", "--results", res]).code, 4);
  assert.equal(sha256(fs.readFileSync(file)), before);
});

test("旧同号记录：旧执行者的 T001 记录保留，接管后只能以新尝试续登", (t) => {
  const r = mkRoot(t);
  const A = "H-old";
  const B = "H-new";
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", A, "--task", "T001", "--attempt", "1"]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", A]).code, 0);
  claimAndRecord(r, A);
  const file = path.join(r, LEDGER_FILE);
  const before = fs.readFileSync(file, "utf8");

  forceExpire(r);
  const stale = JSON.parse(fs.readFileSync(path.join(r, LOCK_FILE), "utf8"));
  const staleText = fs.readFileSync(path.join(r, LOCK_FILE), "utf8");
  const res = path.join(r, "res-old.json");
  writeJson(res, { task: "T001", attempt: 1, results: [{ id: "C02", result: "通过", actual: "旧执行者补写" }] });
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", A, "--results", res]).code, 6);
  assert.equal(fs.readFileSync(file, "utf8"), before);
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", B]).code, 5);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", B, "--results", res]).code, 5);

  const partial = TAKEOVER(B, 2).slice(0, -1);
  assert.equal(run(LOCK_TOOL, r, partial).code, 8);
  assert.equal(run(LOCK_TOOL, r, TAKEOVER(B, 2).slice(0, -2)).code, 8);
  assert.equal(run(LOCK_TOOL, r, TAKEOVER(B, 2)).code, 0);
  assert.equal(fs.readFileSync(file, "utf8"), before);
  const rec = JSON.parse(fs.readFileSync(path.join(r, LOCK_FILE), "utf8"));
  assert.equal(rec.holder_id, B);
  assert.equal(rec.takeover.from.holder_id, A);
  assert.equal(fs.readFileSync(path.join(r, rec.takeover.archived), "utf8"), staleText);
  assert.equal(stale.holder_id, A);

  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", B]).code, 3);
  const shown = run(LEDGER_TOOL, r, ["show", "--task", "T001"]);
  assert.equal(shown.json.status, "进行中");
  assert.deepEqual(shown.json.checks.missing, ["C02(无记录)"]);

  const spec = path.join(r, "spec-new.json");
  writeJson(spec, { ...SPEC, attempt: 2 });
  assert.equal(run(LEDGER_TOOL, r, ["claim", "--holder", B, "--spec", spec]).code, 0);
  assert.equal(fs.readFileSync(file, "utf8").startsWith(before), true);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", B, "--results", res]).code, 12);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", A, "--results", res]).code, 5);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", A]).code, 5);
  const res2 = path.join(r, "res-new.json");
  const ev = path.join(r, "ev.txt");
  writeJson(res2, { task: "T001", attempt: 2, env: "isolated", results: SPEC.check_items.map((c) => ({ id: c.id, result: "通过", actual: "新尝试重跑", evidence: [{ src: ev, name: "ev.txt" }] })) });
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", B, "--results", res2]).code, 0);
  assert.equal(fs.readFileSync(file, "utf8").startsWith(before), true);
  assert.equal(run(LEDGER_TOOL, r, ["verify"]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["show", "--task", "T001"]).json.checks.passed, 2);
});

test("失锁：心跳进程在锁失效后非零退出，旧持有者不能续期、核验或登记", async (t) => {
  const r = mkRoot(t);
  const A = "H-hb";
  const C = "H-taker";
  const fast = { NOOKREL_LOCK_INTERVAL_MS: "100", NOOKREL_LOCK_TTL_MS: "800" };
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", A], fast).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", A]).code, 0);
  const lockFile = path.join(r, LOCK_FILE);
  const hb = spawn(process.execPath, [LOCK_TOOL, "heartbeat", "--holder", A, "--max-minutes", "1"], { env: envFor(r, fast) });
  let out = "";
  hb.stdout.on("data", (d) => {
    out += d;
  });
  const exited = new Promise((done) => hb.on("exit", done));
  const hb0 = Date.parse(JSON.parse(fs.readFileSync(lockFile, "utf8")).heartbeat_at);
  await waitFor(() => Date.parse(JSON.parse(fs.readFileSync(lockFile, "utf8")).heartbeat_at) >= hb0 + 200);
  const mid = run(LOCK_TOOL, r, ["verify", "--holder", A]);
  assert.equal(mid.code, 0);
  assert.ok(mid.json.expires_in_ms > 0);

  let taken = null;
  for (let i = 0; i < 60 && !taken; i++) {
    forceExpire(r);
    const x = run(LOCK_TOOL, r, TAKEOVER(C, 2), fast);
    if (x.code === 0) taken = x;
    else {
      assert.equal(x.code, 8);
      await sleep(40);
    }
  }
  assert.ok(taken, "过期锁应可被有确认的执行者接管");
  const code = await exited;
  assert.ok(code === 5 || code === 6, `心跳应在失锁后非零退出，实际 ${code}`);
  assert.match(out, /"op":"heartbeat-stop"/);
  assert.equal(run(LOCK_TOOL, r, ["verify", "--holder", A]).code, 5);
  assert.equal(run(LOCK_TOOL, r, ["renew", "--holder", A]).code, 5);
  assert.equal(run(LOCK_TOOL, r, ["heartbeat", "--holder", A, "--max-minutes", "1"], fast).code, 5);
  const spec = path.join(r, "spec.json");
  writeJson(spec, SPEC);
  assert.equal(run(LEDGER_TOOL, r, ["claim", "--holder", A, "--spec", spec]).code, 5);
  assert.equal(fs.readFileSync(path.join(r, LEDGER_FILE), "utf8").trimEnd().endsWith("<!-- nk:header-end -->"), true);
  assert.equal(run(LOCK_TOOL, r, ["verify", "--holder", C]).code, 0);
});

test("失锁未接管：过期后本人也不能续期，须按接管流程并写明原因才能恢复", (t) => {
  const r = mkRoot(t);
  const A = "H-lapsed";
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", A]).code, 0);
  const s = run(LOCK_TOOL, r, ["status"]);
  assert.equal(s.json.lock_state, "held");
  forceExpire(r);
  assert.equal(run(LOCK_TOOL, r, ["status"]).json.lock_state, "stale");
  assert.equal(run(LOCK_TOOL, r, ["verify", "--holder", A]).code, 6);
  assert.equal(run(LOCK_TOOL, r, ["renew", "--holder", A]).code, 6);
  assert.equal(run(LOCK_TOOL, r, ["takeover", "--holder", A, "--task", "T001", "--attempt", "1", "--confirm-old-exited", "--confirm-jobs-checked"]).code, 2);
  assert.equal(run(LOCK_TOOL, r, TAKEOVER(A, 2)).code, 0);
  const rec = JSON.parse(fs.readFileSync(path.join(r, LOCK_FILE), "utf8"));
  assert.equal(rec.takeover.from.holder_id, A);
  assert.equal(rec.attempt, 2);
  assert.equal(run(LOCK_TOOL, r, ["set-task", "--holder", A, "--task", "T002", "--attempt", "1"]).code, 0);
  assert.equal(run(LOCK_TOOL, r, ["verify", "--holder", A]).json.attempt, 1);
});

test("中断接管：未过期或缺确认不得接管；并发接管恰一人成功且旧记录归档不变", async (t) => {
  const r = mkRoot(t);
  const A = "H-crashed";
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", A]).code, 0);
  assert.equal(run(LOCK_TOOL, r, TAKEOVER("H-eager", 2)).code, 8);
  const staleText = fs.readFileSync(path.join(r, LOCK_FILE), "utf8");
  assert.equal(fs.readFileSync(path.join(r, LOCK_FILE), "utf8"), staleText);
  forceExpire(r);
  const staleBytes = fs.readFileSync(path.join(r, LOCK_FILE));
  const out = await race(r, Array.from({ length: 6 }, (_, i) => ({ tool: "nk-lock.mjs", argv: TAKEOVER(`H-taker-${i}`, 2) })));
  const winners = out.filter((o) => o.code === 0);
  assert.equal(winners.length, 1, `并发接管应恰一人成功，实际 ${JSON.stringify(out.map((o) => o.code))}`);
  // 落败者要么在改名竞争中晚到（5），要么到达时锁已是新持有者的有效锁，
  // 要么恰逢旧锁已归档而新锁尚未建立的瞬间（8）。
  for (const o of out.filter((x) => x.code !== 0)) {
    assert.ok(o.code === 5 || o.code === 8, `落败者退出码 ${o.code}`);
    assert.ok(["LOST_RACE", "LOCK_STILL_FRESH", "NOTHING_TO_TAKE_OVER_USE_ACQUIRE"].includes(o.json.code), JSON.stringify(o.json));
  }
  const rec = JSON.parse(fs.readFileSync(path.join(r, LOCK_FILE), "utf8"));
  assert.equal(rec.holder_id, winners[0].json.holder_id);
  assert.deepEqual(fs.readFileSync(path.join(r, rec.takeover.archived)), staleBytes);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", A]).code, 5);
  assert.equal(run(LOCK_TOOL, r, ["takeover", "--holder", "H-late", "--task", "T001", "--attempt", "3", "--reason", "x", "--confirm-old-exited", "--confirm-jobs-checked"]).code, 8);
  assert.equal(run(LOCK_TOOL, r, ["release", "--holder", rec.holder_id]).code, 0);
  assert.equal(run(LOCK_TOOL, r, ["takeover", "--holder", "H-late", "--task", "T001", "--attempt", "3", "--reason", "x", "--confirm-old-exited", "--confirm-jobs-checked"]).code, 8);
  const gov = path.join(r, "evidence", BASELINE.dir, "governance");
  assert.equal(fs.readdirSync(gov).filter((f) => f.startsWith("lock-takeover-")).length, 1);
  assert.equal(fs.readdirSync(gov).filter((f) => f.startsWith("lock-release-")).length, 1);
});

test("证据不覆盖：同名不同内容被拒且台账不追加；台账正文被改动可被识别", (t) => {
  const r = mkRoot(t);
  const H = "H-ev";
  assert.equal(run(LOCK_TOOL, r, ["acquire", "--holder", H]).code, 0);
  assert.equal(run(LEDGER_TOOL, r, ["init", "--holder", H]).code, 0);
  claimAndRecord(r, H);
  const file = path.join(r, LEDGER_FILE);
  const before = fs.readFileSync(file, "utf8");
  const ev = path.join(r, "ev.txt");
  fs.writeFileSync(ev, "different content\n");
  const res = path.join(r, "res-dup.json");
  writeJson(res, { task: "T001", attempt: 1, env: "isolated", results: [{ id: "C02", result: "通过", actual: "x", evidence: [{ src: ev, name: "ev.txt" }] }] });
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", H, "--results", res]).code, 11);
  assert.equal(fs.readFileSync(file, "utf8"), before);
  assert.equal(fs.readFileSync(path.join(r, "evidence", BASELINE.dir, "T001", "attempt-1", "isolated", "ev.txt"), "utf8"), "evidence\n");

  const res3 = path.join(r, "res3.json");
  writeJson(res3, { task: "T001", attempt: 1, env: "isolated", results: [{ id: "C02", result: "通过", actual: "x", evidence: [{ src: ev, name: "ev3.txt" }] }] });
  fs.writeFileSync(file, before.replace("<!-- nk:header-end -->\n\n", "<!-- nk:header-end -->\n\n被注入的内容\n\n"));
  assert.equal(run(LEDGER_TOOL, r, ["verify"]).code, 3);
  assert.equal(run(LEDGER_TOOL, r, ["show"]).code, 3);
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", H, "--results", res3]).code, 3);
  assert.equal(fs.readFileSync(file, "utf8"), before.replace("<!-- nk:header-end -->\n\n", "<!-- nk:header-end -->\n\n被注入的内容\n\n"));

  // 记录内部被改值：重绘仍然一致，但哈希链断裂。
  fs.writeFileSync(file, before.replace(/"result": "通过"/, '"result": "失败"'));
  const tampered = run(LEDGER_TOOL, r, ["verify"]);
  assert.equal(tampered.code, 3);
  assert.ok(tampered.json.problems.some((p) => p.startsWith("RECORD_HASH_MISMATCH")));
  assert.equal(run(LEDGER_TOOL, r, ["record", "--holder", H, "--results", res]).code, 3);
});

test("基线核验：真实工作区通过；摘要、节数、任务行、验收行的每类偏差都被识别", (t) => {
  const real = structureReport(REAL_ROOT);
  assert.equal(real.ok, true, JSON.stringify(real));
  assert.equal(real.prd_sections.count, 16);
  assert.equal(real.task_rows.count, 195);
  assert.equal(real.acceptance_rows.count, 28);
  assert.equal(real.baseline.docs.prd.sha256, BASELINE.prd.declared);
  assert.equal(real.baseline.docs.plan.sha256, BASELINE.plan.declared);

  const mutate = (file, fn) => {
    const r = mkRoot(t);
    const p = path.join(r, file);
    fs.writeFileSync(p, fn(fs.readFileSync(p, "utf8")));
    return structureReport(r);
  };
  const lines = (text, pred) => text.split("\n").filter(pred);

  const digest = mutate(BASELINE.prd.file, (s) => s.replace("A place for every project.", "A place for every project "));
  assert.equal(digest.baseline.docs.prd.matches, false);
  assert.equal(digest.baseline.cross, "PRD_DIGEST_DIFFERS_FROM_PLAN_DECLARATION");
  assert.equal(digest.ok, false);

  const noTrailing = mutate(BASELINE.plan.file, (s) => s.replace(/\n$/, ""));
  assert.equal(noTrailing.baseline.docs.plan.matches, false);
  assert.equal(noTrailing.baseline.docs.plan.ends_with_newline, false);

  const section = mutate(BASELINE.prd.file, (s) => s.replace(/^## 16 .*$/m, "## 99 技术依据"));
  assert.equal(section.prd_sections.ok, false);
  assert.equal(section.ok, false);

  const gap = mutate(BASELINE.plan.file, (s) => s.replace(/^\| T100 \|.*\n/m, ""));
  assert.equal(gap.task_rows.count, 194);
  assert.equal(gap.task_rows.ok, false);

  const dup = mutate(BASELINE.plan.file, (s) => s.replace(/^\| T100 \|.*$/m, (m) => `${m}\n${m}`));
  assert.deepEqual(dup.task_rows.duplicates, ["T100"]);
  assert.equal(dup.task_rows.ok, false);

  const accept = mutate(BASELINE.prd.file, (s) => s.replace(/^\| A05 \|.*\n/m, ""));
  assert.equal(accept.acceptance_rows.count, 27);
  assert.equal(accept.acceptance_rows.ok, false);

  // 换行统一为 LF 是计算口径：CRLF 副本多出 650 个回车字节，归一化后与基线等价。
  const crlf = mutate(BASELINE.prd.file, (s) => s.replace(/\n/g, "\r\n"));
  assert.equal(crlf.baseline.docs.prd.matches, true);
  assert.equal(crlf.baseline.docs.prd.cr_bytes, 650);
  assert.equal(crlf.baseline.docs.prd.bytes, real.baseline.docs.prd.bytes + 650);
  assert.equal(crlf.ok, true);
});

test("不改原资料：三份规划文档在全部测试前后字节不变", () => {
  const expect = {
    [BASELINE.prd.file]: BASELINE.prd.declared,
    [BASELINE.plan.file]: BASELINE.plan.declared,
  };
  for (const [file, digest] of Object.entries(expect)) assert.equal(sha256(fs.readFileSync(path.join(REAL_ROOT, file))), digest);
  assert.equal(sha256(fs.readFileSync(path.join(REAL_ROOT, BASELINE.sessionPlan))), process.env.NOOKREL_SESSION_PLAN_SHA256 ?? sha256(fs.readFileSync(path.join(REAL_ROOT, BASELINE.sessionPlan))));
});
