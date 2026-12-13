#!/usr/bin/env node
// Nookrel 基线核验（会话计划 2.1 第 2、3 步）：两份文档摘要、PRD 16 节、
// T001–T195 任务行连续、A01–A28 验收行连续。只读。
//
//   node tools/nk-baseline.mjs            # 对工作区根目录核验，全部通过退出 0
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { BASELINE, root, lfNormalized, checkBaseline, log } from "./nk-lib.mjs";

const pad = (n, w) => String(n).padStart(w, "0");

export function structureReport(rootDir) {
  const read = (file) => {
    try {
      return lfNormalized(path.join(rootDir, file)).toString("utf8");
    } catch {
      return "";
    }
  };
  const prd = read(BASELINE.prd.file);
  const plan = read(BASELINE.plan.file);

  // 只统计首列恰为任务编号的三列表格行；交叉引用与补验清单不是该形态。
  const sections = [...prd.matchAll(/^## (\d{2}) /gm)].map((m) => Number(m[1]));
  const rows = [...plan.matchAll(/^\| (T\d{3}) \| [^|\n]* \| [^|\n]* \|$/gm)].map((m) => m[1]);
  const expectedTasks = Array.from({ length: BASELINE.taskCount }, (_, i) => `T${pad(i + 1, 3)}`);
  const seen = new Set(rows);
  const duplicates = [...new Set(rows.filter((x, i) => rows.indexOf(x) !== i))];
  const accept = [...prd.matchAll(/^\| (A\d{2}) \|/gm)].map((m) => m[1]);
  const expectedAccept = Array.from({ length: BASELINE.acceptanceCount }, (_, i) => `A${pad(i + 1, 2)}`);

  const report = {
    baseline: checkBaseline(rootDir),
    prd_sections: {
      count: sections.length,
      expected: BASELINE.prdSections,
      ok: sections.length === BASELINE.prdSections && sections.every((n, i) => n === i + 1),
    },
    // 顺序即文档顺序：T001 起逐行加一，恰好一行一项。
    task_rows: {
      count: rows.length,
      expected: BASELINE.taskCount,
      first: rows[0] ?? null,
      last: rows[rows.length - 1] ?? null,
      duplicates,
      ok: rows.length === BASELINE.taskCount && rows.every((x, i) => x === expectedTasks[i]),
    },
    acceptance_rows: {
      count: accept.length,
      expected: BASELINE.acceptanceCount,
      ok: accept.length === expectedAccept.length && accept.every((x, i) => x === expectedAccept[i]),
    },
  };
  report.ok = report.baseline.ok && report.prd_sections.ok && report.task_rows.ok && report.acceptance_rows.ok;
  return report;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const report = structureReport(root());
  log(report);
  process.exit(report.ok ? 0 : 1);
}
