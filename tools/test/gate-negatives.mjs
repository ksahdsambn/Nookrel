#!/usr/bin/env node
// T006 C01 串行校验器反例测试：在隔离台账副本模拟旧基线、跳号、上项失败、缺证据、重复领取与到期外部条件缺口。
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "nookrel-gate-neg-"));
let passed = 0;
let failed = 0;

function copyTree(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const ent of fs.readdirSync(src, { withFileTypes: true })) {
    const s = path.join(src, ent.name);
    const d = path.join(dst, ent.name);
    if (ent.isDirectory()) copyTree(s, d);
    else fs.copyFileSync(s, d);
  }
}

function makeSandbox() {
  const dir = path.join(tmp, `sb-${Date.now()}-${Math.random().toString(16).slice(2)}`);
  fs.mkdirSync(dir, { recursive: true });
  for (const f of ["Nookrel-PRD.md", "Nookrel-Implementation-Plan.md", "Nookrel-Session-Plan.md"]) {
    fs.copyFileSync(f, path.join(dir, f));
  }
  // Anchor sandbox ledger at T006 claimed (REC-T006-0072) so tests stay deterministic as real ledger grows.
  const prog = fs.readFileSync("Nookrel-Progress.md", "utf8");
  const afterClaim = prog.indexOf("\n### REC-T006-0073");
  fs.writeFileSync(path.join(dir, "Nookrel-Progress.md"), afterClaim > 0 ? prog.slice(0, afterClaim) + "\n" : prog);
  const evBase = "evidence/baseline-2026-12-13";
  for (const ent of fs.readdirSync(evBase, { withFileTypes: true })) {
    if (ent.isDirectory() && /^T\d{3}$/.test(ent.name)) {
      copyTree(path.join(evBase, ent.name), path.join(dir, evBase, ent.name));
    }
  }
  copyTree("app/docs/conditions", path.join(dir, "app/docs/conditions"));
  copyTree("app/docs/architecture", path.join(dir, "app/docs/architecture"));
  copyTree("tools/trace", path.join(dir, "tools/trace"));
  return dir;
}

function runGate(dir, task, mode = "claim") {
  const r = spawnSync(process.execPath, ["tools/nk-gate.mjs", "--root", dir, "--task", task, "--mode", mode], { encoding: "utf8" });
  return { status: r.status ?? 1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

function check(name, cond, detail = "") {
  if (cond) {
    passed++;
    console.log(`ok ${passed + failed} - ${name}`);
  } else {
    failed++;
    console.log(`not ok ${passed + failed} - ${name} :: ${detail}`);
  }
}

try {
  // G01: 旧基线被拦截
  {
    const sb = makeSandbox();
    fs.appendFileSync(path.join(sb, "Nookrel-PRD.md"), "\n<!-- tampered -->\n");
    const r = runGate(sb, "T007", "claim");
    check("G01 旧基线/改动基线被拦截", r.status !== 0 && r.stdout.includes("BASELINE_MISMATCH"), r.stdout);
  }

  // G02: 跳号被拦截（T006 还在进行中，尝试领取 T007 或 T008）
  {
    const sb = makeSandbox();
    const r = runGate(sb, "T008", "claim");
    check("G02 跳号领取 T008 被拦截", r.status !== 0 && (r.stdout.includes("SKIPPED_TASK") || r.stdout.includes("PRIOR_NOT_PASSED")), r.stdout);
  }

  // G03: 上项失败/未通过被拦截（T006 未通过时尝试领取 T007）
  {
    const sb = makeSandbox();
    const r = runGate(sb, "T007", "claim");
    check("G03 上项未通过时领取 T007 被拦截", r.status !== 0 && r.stdout.includes("PRIOR_NOT_PASSED"), r.stdout);
  }

  // G04: 缺证据被拦截（删除 T005 的一份已登记证据文件）
  {
    const sb = makeSandbox();
    const evDir = path.join(sb, "evidence/baseline-2026-12-13/T005/attempt-1/local-win32");
    const firstFile = fs.readdirSync(evDir)[0];
    fs.unlinkSync(path.join(evDir, firstFile));
    const r = runGate(sb, "T006", "pass");
    check("G04 缺失已登记证据文件被拦截", r.status !== 0 && r.stdout.includes("MISSING_EVIDENCE"), r.stdout);
  }

  // G05: 重复领取被拦截（T005 已通过、T006 进行中）
  {
    const sb = makeSandbox();
    const r1 = runGate(sb, "T005", "claim");
    const r2 = runGate(sb, "T006", "claim");
    check("G05 重复领取已通过项 T005 被拦截", r1.status !== 0 && r1.stdout.includes("DUPLICATE_CLAIM"), r1.stdout);
    check("G06 重复领取进行中项 T006 被拦截", r2.status !== 0 && r2.stdout.includes("DUPLICATE_CLAIM"), r2.stdout);
  }

  // G07: 到期外部条件缺口被拦截（在隔离副本将 EC-09 置为待提供，模拟 T058 缺字体条件）
  {
    const sb = makeSandbox();
    const condPath = path.join(sb, "app/docs/conditions/external-conditions.json");
    const cond = JSON.parse(fs.readFileSync(condPath, "utf8"));
    const ec09 = cond.conditions.find((c) => c.id === "EC-09");
    if (ec09) {
      ec09.status = "待提供";
      delete ec09.verified;
    }
    fs.writeFileSync(condPath, JSON.stringify(cond, null, 2) + "\n");
    const r = runGate(sb, "T058", "claim");
    check("G07 到期外部条件缺口（T058）被并入拦截", r.status !== 0 && r.stdout.includes("EXTERNAL_CONDITION_DUE"), r.stdout);
  }

  // G08: 正常副本（在移除 T006 进行中记录后的历史节点，校验合法领取 T006 通过）
  {
    const sb = makeSandbox();
    const progPath = path.join(sb, "Nookrel-Progress.md");
    const content = fs.readFileSync(progPath, "utf8");
    const cut = content.indexOf("\n### REC-T006-");
    fs.writeFileSync(progPath, content.slice(0, cut) + "\n");
    const r = runGate(sb, "T006", "claim");
    check("G08 正常台账副本领取 T006 通过", r.status === 0, r.stdout);
  }

  console.log(`# cases=${passed + failed} failed=${failed}`);
  process.exit(failed === 0 ? 0 : 1);
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
