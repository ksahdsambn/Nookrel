// 并发接管复现脚本（T001 C09 证据 takeover-repro.txt 的复现步骤）。
// 用法：node tools/test/takeover-repro.mjs [轮数，默认 40]
// 多轮竞争后核对：恰一个成功者，且其归档文件存在。
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { replaceLock } from "../nk-lib.mjs";

const TOOLS = path.resolve(import.meta.dirname, "..");
const REAL_ROOT = path.resolve(TOOLS, "..");
const LOCK_TOOL = path.join(TOOLS, "nk-lock.mjs");
const rounds = Number(process.argv[2] ?? 40);

function race(rootDir, jobs) {
  return Promise.all(
    jobs.map(
      (job) =>
        new Promise((resolve) => {
          const child = spawn(process.execPath, [path.join(TOOLS, "test", "gate-child.mjs"), "nk-lock.mjs", ...job.argv], {
            env: { ...process.env, NOOKREL_ROOT: rootDir },
            stdio: ["pipe", "pipe", "pipe"],
          });
          let out = "";
          const exited = new Promise((done) => child.on("exit", done));
          child.stdout.on("data", (d) => {
            out += d;
            if (out.includes("ready\n") && !child.stdin.writableEnded) child.stdin.write("go\n");
          });
          exited.then((code) => {
            const line = out.split("\n").find((l) => l.startsWith("{"));
            resolve({ holder: job.holder, code, json: line ? JSON.parse(line) : null, raw: out });
          });
        }),
    ),
  );
}

let anomalies = 0;
for (let round = 1; round <= rounds; round++) {
  const r = fs.mkdtempSync(path.join(os.tmpdir(), "nookrel-takeover-dbg-"));
  for (const f of ["Nookrel-PRD.md", "Nookrel-Implementation-Plan.md"]) fs.copyFileSync(path.join(REAL_ROOT, f), path.join(r, f));
  const lock = path.join(r, "Nookrel-Execution.lock");
  await race(r, [{ holder: "A", argv: ["acquire", "--holder", "A"] }]);
  const rec = JSON.parse(fs.readFileSync(lock, "utf8"));
  rec.heartbeat_at = new Date(Date.now() - 600000).toISOString();
  rec.expires_at = new Date(Date.now() - 300000).toISOString();
  replaceLock(r, rec);
  const holders = Array.from({ length: 6 }, (_, i) => `T${i}`);
  const out = await race(r, holders.map((h) => ({ holder: h, argv: ["takeover", "--holder", h, "--task", "T001", "--attempt", "2", "--reason", "x", "--confirm-old-exited", "--confirm-jobs-checked"] })));
  const winners = out.filter((o) => o.code === 0);
  const gov = path.join(r, "evidence", "baseline-2026-12-13", "governance");
  const files = fs.existsSync(gov) ? fs.readdirSync(gov) : [];
  const final = fs.existsSync(lock) ? JSON.parse(fs.readFileSync(lock, "utf8")) : null;
  const archivedExists = final?.takeover ? fs.existsSync(path.join(r, final.takeover.archived)) : null;
  const bad = winners.length !== 1 || archivedExists !== true;
  if (bad) {
    anomalies++;
    console.log(`ROUND ${round} winners=${winners.length} archivedExists=${archivedExists}`);
    for (const o of out) console.log("  ", o.holder, o.code, o.json?.code, o.json?.archived ?? "");
    console.log("   final holder:", final?.holder_id, "archived:", final?.takeover?.archived);
    console.log("   governance:", files);
  }
  fs.rmSync(r, { recursive: true, force: true });
}
console.log(`rounds=${rounds} anomalies=${anomalies}`);
