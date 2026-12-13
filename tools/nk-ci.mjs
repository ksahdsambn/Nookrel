#!/usr/bin/env node
// Nookrel 统一门禁与证据归档入口（T006 C06）。
// 串联基线核验、自动串行校验、协议/追踪/架构/外部条件/双语/许可/凭据检查，
// 任何子项非零退出、超时或跳过（TAP "# skipped" > 0）均判整条门禁失败。
// 用法：node tools/nk-ci.mjs --task T006 [--mode pass|claim] [--out .nk-work/T006/evidence/c06-ci-report.json]
import fs from "node:fs";
import { spawnSync } from "node:child_process";

const args = process.argv.slice(2);
const arg = (name, def = null) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : def;
};

const task = arg("task", "T006");
const mode = arg("mode", null);
const outPath = arg("out", null);
const env = {
  ...process.env,
  NOOKREL_SESSION_PLAN_SHA256: "40A37AEC9A0D8B8728C125292E486CA9A122D00ED6B5049C2F262AE57B09EC1B",
};

const steps = [
  { name: "baseline", cmd: [process.execPath, "tools/nk-baseline.mjs"], timeout: 30_000 },
  ...(mode ? [{ name: "serial-gate", cmd: [process.execPath, "tools/nk-gate.mjs", "--task", task, "--mode", mode], timeout: 30_000 }] : []),
  { name: "gate-negatives", cmd: [process.execPath, "tools/test/gate-negatives.mjs"], timeout: 60_000 },
  { name: "protocol-tests", cmd: [process.execPath, "--test", "--test-reporter=tap", "tools/test/protocol.test.mjs", "tools/test/handoff.test.mjs"], timeout: 90_000 },
  { name: "trace-check", cmd: [process.execPath, "tools/nk-trace.mjs", "check"], timeout: 30_000 },
  { name: "trace-verify", cmd: [process.execPath, "tools/nk-trace.mjs", "verify"], timeout: 30_000 },
  { name: "arch-check", cmd: [process.execPath, "tools/nk-arch.mjs", "check"], timeout: 30_000 },
  { name: "arch-verify", cmd: [process.execPath, "tools/nk-arch.mjs", "verify"], timeout: 30_000 },
  { name: "conditions-check", cmd: [process.execPath, "tools/nk-conditions.mjs", "check"], timeout: 30_000 },
  { name: "conditions-verify", cmd: [process.execPath, "tools/nk-conditions.mjs", "verify"], timeout: 30_000 },
  { name: "conditions-due", cmd: [process.execPath, "tools/nk-conditions.mjs", "due", "--task", task], timeout: 30_000 },
  { name: "workspace-check", cmd: [process.execPath, "tools/nk-workspace-check.mjs"], timeout: 30_000 },
  { name: "contract-check", cmd: [process.execPath, "tools/nk-contract-check.mjs"], timeout: 30_000 },
  { name: "i18n-check", cmd: [process.execPath, "tools/nk-i18n-check.mjs", "--locales", "app/web/src/i18n/locales", "--src", "app/web/src"], timeout: 30_000 },
  { name: "license-check", cmd: [process.execPath, "tools/nk-license-check.mjs"], timeout: 30_000 },
  { name: "secret-scan", cmd: [process.execPath, "tools/nk-secret-scan.mjs", "--dir", "app"], timeout: 30_000 },
  { name: "t005-negatives", cmd: [process.execPath, "tools/test/t005-negatives.mjs"], timeout: 30_000 },
  { name: "ledger-verify", cmd: [process.execPath, "tools/nk-ledger.mjs", "verify"], timeout: 30_000 },
];

const results = [];
let allOk = true;
for (const s of steps) {
  const t0 = Date.now();
  const r = spawnSync(s.cmd[0], s.cmd.slice(1), {
    env,
    encoding: "utf8",
    timeout: s.timeout,
    maxBuffer: 16 * 1024 * 1024,
  });
  const ms = Date.now() - t0;
  const timedOut = r.error?.code === "ETIMEDOUT";
  const stdout = r.stdout ?? "";
  const skippedMatch = /^# skipped (\d+)/m.exec(stdout);
  const skipped = skippedMatch ? Number(skippedMatch[1]) : 0;
  const ok = !timedOut && r.status === 0 && skipped === 0;
  if (!ok) allOk = false;
  results.push({ name: s.name, ok, exit: r.status, timed_out: timedOut, skipped, ms });
  console.log(`${ok ? "PASS" : "FAIL"} ${s.name} (exit=${r.status}, skipped=${skipped}, ${ms}ms)`);
}

const report = { ok: allOk, task, mode, generated_at: new Date().toISOString(), steps: results };
if (outPath) fs.writeFileSync(outPath, JSON.stringify(report, null, 2) + "\n");
process.exit(allOk ? 0 : 1);
