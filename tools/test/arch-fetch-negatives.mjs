#!/usr/bin/env node
// T003 抓取工具的反例：包查询失败时不写快照并非零退出（需要联网，只读公共注册表的公开元数据）；
// compare 能报出新快照与登记快照之间的版本、许可差异（离线）。输出 TAP，任一类不符即退出 1。
//
//   node tools/test/arch-fetch-negatives.mjs
//
// 前提：已有登记快照 app/docs/architecture/registry-snapshot.json。
//
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { root, SCRATCH_DIR } from "../nk-lib.mjs";
import { ARCH_DIR, SNAPSHOT_FILE } from "../nk-arch-lib.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const TOOL = path.resolve(HERE, "..", "nk-arch-fetch.mjs");
const rootDir = root();
const registered = path.join(rootDir, ARCH_DIR, SNAPSHOT_FILE);

function run(args, envDir) {
  const r = spawnSync(process.execPath, [TOOL, ...args], { cwd: rootDir, env: { ...process.env, ...(envDir ? { NOOKREL_ROOT: envDir } : {}) }, encoding: "utf8" });
  let json = null;
  try {
    json = JSON.parse(r.stdout.trim().split("\n").pop());
  } catch {
    json = null;
  }
  return { code: r.status, json, stderr: r.stderr };
}

const results = [];
const ok = (title, problems) => {
  if (problems.length) results.push({ title, problems, failed: true });
  else results.push({ title, problems, failed: false });
};

// 包查询失败：隔离目录的依赖登记只含一个注册表里不存在的包，输出到隔离目录内的文件。
function queryFailure(dir, registry, name, ok, note) {
  const arch = path.join(dir, ARCH_DIR);
  fs.mkdirSync(arch, { recursive: true });
  fs.writeFileSync(
    path.join(arch, "dependencies.json"),
    JSON.stringify([{ id: "bogus", kind: "crate", registry, name, layer: "数据", prd: ["占位"], scope: "runtime", decision: "fixed", condition: [], features: { default: false, enable: [] }, role: "占位", limits: ["有上限"], alternatives: [], verify: ["T009"], resident: false }]) + "\n",
  );
  const out = path.join(dir, "snapshot.json");
  fs.rmSync(out, { force: true });
  const r = run(["fetch", "--out", out], dir);
  const problems = [];
  if (r.code !== 3) problems.push(`退出码应为 3，实际 ${r.code}`);
  if (r.json?.code !== "PACKAGE_QUERY_FAILED") problems.push(`未报告包查询失败：${JSON.stringify(r.json ?? r.stderr).slice(0, 200)}`);
  if (r.json?.snapshot_written !== false) problems.push("未写明不写快照");
  if (fs.existsSync(out)) problems.push("查询失败仍写出了快照");
  ok(note, problems);
}

function compareSelf() {
  const r = run(["compare", "--fresh", registered]);
  const registered0 = JSON.parse(fs.readFileSync(registered, "utf8"));
  const problems = [];
  if (r.code !== 0) problems.push(`退出码应为 0，实际 ${r.code}`);
  if (r.json?.drift?.length !== 0) problems.push("与自身比较不应有差异");
  if (r.json?.packages !== registered0.packages.filter((p) => p.ok).length) problems.push("参与比较的包数与登记快照不符");
  ok("compare 与登记快照自身比较无差异", problems);
}

function compareDrift(dir) {
  const fresh = path.join(dir, "fresh-snapshot.json");
  const j = JSON.parse(fs.readFileSync(registered, "utf8"));
  const okPkgs = j.packages.filter((p) => p.ok);
  if (okPkgs.length < 4) throw new Error("用例前提：登记快照至少有 4 个查询成功的包");
  okPkgs[0].latest = "0.0.0-nookrel-test";
  okPkgs[1].license = "MIT OR GPL-2.0-only";
  const removed = okPkgs[2];
  j.packages.push({ ...okPkgs[3], registry: okPkgs[3].registry === "crates" ? "npm" : "crates", name: "nookrel-package-not-in-registered-snapshot", latest: "0.0.0" });
  j.packages = j.packages.filter((p) => p !== removed);
  fs.writeFileSync(fresh, JSON.stringify(j) + "\n");
  const r = run(["compare", "--fresh", fresh]);
  const drift = Array.isArray(r.json?.drift) ? r.json.drift : [];
  const key = (p) => `${p.registry}:${p.name}`;
  const problems = [];
  if (r.code !== 0) problems.push(`退出码应为 0，实际 ${r.code}`);
  if (drift.length !== 4) problems.push(`应报出 4 处差异，实际 ${drift.length}`);
  if (!drift.some((d) => d.package === key(okPkgs[0]) && String(d.fresh).startsWith("0.0.0-nookrel-test"))) problems.push("未报出版本变化");
  if (!drift.some((d) => d.package === key(okPkgs[1]) && String(d.fresh).includes("GPL-2.0-only"))) problems.push("未报出许可变化");
  if (!drift.some((d) => d.package === key(removed) && d.kind === "新快照中缺失")) problems.push("未报出包缺失");
  if (!drift.some((d) => d.kind === "登记快照中缺失")) problems.push("未报出新快照多出的包");
  ok("compare 报出版本、许可、缺失与新增四类差异", problems);
}

function main() {
  if (!fs.existsSync(registered)) {
    process.stdout.write("1..1\nnot ok 1 - 缺少登记快照，先运行 fetch\n");
    return 1;
  }
  const dir = path.join(rootDir, SCRATCH_DIR, `arch-fetch-negatives-${process.pid}`);
  fs.mkdirSync(dir, { recursive: true });
  try {
    queryFailure(path.join(dir, "crate"), "crates", "nookrel-crate-that-does-not-exist-0000", ok, "不存在的 crate：包查询失败时不写快照并非零退出");
    queryFailure(path.join(dir, "npm"), "npm", "nookrel-package-that-does-not-exist-0000", ok, "不存在的 npm 包：包查询失败时不写快照并非零退出");
    compareSelf();
    compareDrift(dir);
  } catch (e) {
    ok("脚本自身失效", [String(e.message).slice(0, 200)]);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  const failed = results.filter((r) => r.failed).length;
  const out = [`1..${results.length}`];
  results.forEach((r, i) => {
    out.push(`${r.problems.length ? "not ok" : "ok"} ${i + 1} - ${r.title}`);
    for (const p of r.problems) out.push(`# ${p}`);
  });
  out.push(`# cases=${results.length} failed=${failed} snapshot=${ARCH_DIR}/${SNAPSHOT_FILE}`);
  process.stdout.write(out.join("\n") + "\n");
  return failed ? 1 : 0;
}

process.exit(main());
